use serde_json::json;
use sha1::{Digest, Sha1};
use ytm_core::{
    ArtistRef, ArtistSummary, HomeItem, LikeStatus, Lyrics, LyricsSource, SearchFilter,
    SearchResults, SessionData, Track, YtmError,
};

use crate::actions::parse_account_menu_response;
use crate::auth::{
    compute_authorization_header_at, delete_session_at_path, extract_cookie_value,
    load_session_from_path, parse_auth_input, save_session_to_path, YTM_ORIGIN, YT_ORIGIN,
};
use crate::browse::{
    best_thumbnail, parse_artist_detail_response, parse_duration_str, parse_home_feed_response,
    parse_library_playlists_response, parse_metadata_runs_with_refs,
    parse_playlist_detail_response,
};
use crate::client::PlayerClientProfile;
use crate::lyrics::{
    clean_artist_name, clean_track_title, parse_lrc, parse_plain_lyrics_from_browse,
    parse_ytm_timed_lyrics_response,
};
use crate::player::{parse_next_queue_response, select_best_audio_stream};
use crate::search::{filter_params, parse_search_response, pick_best_artist_browse_id};
use crate::YtmClient;

// ---------------------------------------------------------------------------
// Auth parsing, SAPISIDHASH, and session persistence tests
// ---------------------------------------------------------------------------

#[test]
fn parses_curl_bash_with_b_flag_and_headers() {
    let input = r#"curl 'https://music.youtube.com/youtubei/v1/browse?prettyPrint=false' \
  -H 'accept: */*' \
  -H 'x-goog-authuser: 2' \
  -H 'x-goog-pageid: 109876543210' \
  -b 'VISITOR_INFO1_LIVE=xyz; SAPISID=abc/123; __Secure-1PAPISID=one/111; __Secure-3PAPISID=three/333' \
  --compressed"#;

    let session = parse_auth_input(input).expect("bash cURL should parse");
    assert_eq!(session.auth_user, "2");
    assert_eq!(session.page_id.as_deref(), Some("109876543210"));
    assert_eq!(
        extract_cookie_value(&session.cookie, "SAPISID"),
        Some("abc/123")
    );
    assert_eq!(
        extract_cookie_value(&session.cookie, "__Secure-3PAPISID"),
        Some("three/333")
    );
}

#[test]
fn parses_curl_bash_with_header_cookie_and_double_quotes() {
    let input = r#"curl "https://music.youtube.com/youtubei/v1/next" \
  --header="Cookie: SID=foo; SAPISID=bar/baz" \
  --header "X-Goog-AuthUser: 1""#;

    let session = parse_auth_input(input).expect("bash double-quoted cURL should parse");
    assert_eq!(session.auth_user, "1");
    assert_eq!(session.page_id, None);
    assert_eq!(
        extract_cookie_value(&session.cookie, "SAPISID"),
        Some("bar/baz")
    );
}

#[test]
fn parses_curl_cmd_chrome_caret_style() {
    let input = "curl ^\"https://music.youtube.com/youtubei/v1/browse?prettyPrint=false^\" ^\r\n\
  -H ^\"accept: */*^\" ^\r\n\
  -H ^\"x-goog-authuser: 0^\" ^\r\n\
  -H ^\"x-goog-pageid: 999888^\" ^\r\n\
  -b ^\"PREF=f6=40000^&hl=en; SAPISID=cmd123/A^^B; __Secure-3PAPISID=cmd3p/ZZ^\"";

    let session = parse_auth_input(input).expect("Windows Chrome cmd cURL should parse");
    assert_eq!(session.auth_user, "0");
    assert_eq!(session.page_id.as_deref(), Some("999888"));
    assert_eq!(
        extract_cookie_value(&session.cookie, "SAPISID"),
        Some("cmd123/A^B")
    );
    assert_eq!(
        extract_cookie_value(&session.cookie, "__Secure-3PAPISID"),
        Some("cmd3p/ZZ")
    );
}

#[test]
fn parses_curl_cmd_firefox_double_quote_style() {
    let input = "curl \"https://music.youtube.com/youtubei/v1/browse\" ^\n\
  -H \"Cookie: HSID=1; __Secure-3PAPISID=ff3p/999\" ^\n\
  -H \"X-Goog-AuthUser: 3\"";

    let session = parse_auth_input(input).expect("Windows Firefox cmd cURL should parse");
    assert_eq!(session.auth_user, "3");
    assert_eq!(
        extract_cookie_value(&session.cookie, "__Secure-3PAPISID"),
        Some("ff3p/999")
    );
}

#[test]
fn parses_fetch_snippet() {
    let input = r#"fetch("https://music.youtube.com/youtubei/v1/browse?prettyPrint=false", {
  "headers": {
    "accept": "*/*",
    "x-goog-authuser": "1",
    "x-goog-pageid": "brand-42",
    "cookie": "SID=111; SAPISID=fetch_sap/1; __Secure-3PAPISID=fetch_3p/3"
  },
  "body": "{}",
  "method": "POST"
});"#;

    let session = parse_auth_input(input).expect("Copy as fetch should parse");
    assert_eq!(session.auth_user, "1");
    assert_eq!(session.page_id.as_deref(), Some("brand-42"));
    assert_eq!(
        extract_cookie_value(&session.cookie, "SAPISID"),
        Some("fetch_sap/1")
    );
}

#[test]
fn parses_raw_http_headers_and_raw_cookie_string() {
    let raw_headers = "\
POST /youtubei/v1/browse?prettyPrint=false HTTP/2
Host: music.youtube.com
X-Goog-AuthUser: 4
Cookie: LOGIN_INFO=abc; SAPISID=hdr_sap/777
Origin: https://music.youtube.com";

    let s1 = parse_auth_input(raw_headers).expect("raw HTTP headers should parse");
    assert_eq!(s1.auth_user, "4");
    assert_eq!(extract_cookie_value(&s1.cookie, "SAPISID"), Some("hdr_sap/777"));

    let raw_cookie = "SID=aaa; __Secure-3PAPISID=raw_3p/888; PREF=tz=UTC";
    let s2 = parse_auth_input(raw_cookie).expect("raw cookie string should parse");
    assert_eq!(s2.auth_user, "0");
    assert_eq!(
        extract_cookie_value(&s2.cookie, "__Secure-3PAPISID"),
        Some("raw_3p/888")
    );
}

#[test]
fn rejects_auth_input_missing_sapisid() {
    let err = parse_auth_input("PREF=hl=en; VISITOR_INFO1_LIVE=xyz").unwrap_err();
    assert!(matches!(err, YtmError::InvalidAuth(_)));
}

#[test]
fn computes_exact_sapisidhash_variants() {
    let ts = 1_700_000_000u64;
    let cookie = "SAPISID=sap_val; __Secure-1PAPISID=one_val; __Secure-3PAPISID=three_val";
    let header = compute_authorization_header_at(cookie, YTM_ORIGIN, ts).expect("hash");

    let expected_hash = |val: &str| {
        let mut h = Sha1::new();
        h.update(format!("{ts} {val} {YTM_ORIGIN}").as_bytes());
        hex::encode(h.finalize())
    };

    let expected = format!(
        "SAPISIDHASH {ts}_{} SAPISID1PHASH {ts}_{} SAPISID3PHASH {ts}_{}",
        expected_hash("three_val"),
        expected_hash("one_val"),
        expected_hash("three_val")
    );
    assert_eq!(header, expected);

    // Fallback to SAPISID alone when __Secure-* cookies are absent
    let fallback_only = compute_authorization_header_at("SAPISID=only_sap", YTM_ORIGIN, ts).unwrap();
    assert_eq!(
        fallback_only,
        format!("SAPISIDHASH {ts}_{}", expected_hash("only_sap"))
    );

    // Origin-specific SAPISIDHASH differs between music.youtube.com and www.youtube.com
    let yt_header = compute_authorization_header_at(cookie, YT_ORIGIN, ts).expect("yt hash");
    assert_ne!(header, yt_header);
    assert!(yt_header.starts_with(&format!("SAPISIDHASH {ts}_")));
}

#[test]
fn persists_and_deletes_session_file_with_unix_permissions() {
    let dir = std::env::temp_dir().join(format!(
        "ytm-api-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let path = dir.join("session.json");
    let session = SessionData {
        cookie: "SAPISID=test_cookie".into(),
        auth_user: "0".into(),
        page_id: None,
        account: None,
    };

    save_session_to_path(&path, &session).expect("save session");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        let file_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(file_mode, 0o600);
    }

    let loaded = load_session_from_path(&path).expect("load session");
    assert_eq!(loaded, Some(session));

    delete_session_at_path(&path).expect("delete session");
    assert_eq!(load_session_from_path(&path).unwrap(), None);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Duration, thumbnail, and InnerTube JSON fixture parsing tests
// ---------------------------------------------------------------------------

#[test]
fn parses_durations_strictly() {
    assert_eq!(parse_duration_str("0:00"), Some(0));
    assert_eq!(parse_duration_str("3:45"), Some(225));
    assert_eq!(parse_duration_str("12:09"), Some(729));
    assert_eq!(parse_duration_str("1:02:03"), Some(3723));
    assert_eq!(parse_duration_str(" 4:20 "), Some(260));
    assert_eq!(parse_duration_str("1:65"), None);
    assert_eq!(parse_duration_str("Song"), None);
    assert_eq!(parse_duration_str("2024"), None);
    assert_eq!(parse_duration_str(""), None);
}

#[test]
fn selects_highest_res_square_thumbnail() {
    let val = json!({
        "musicThumbnailRenderer": {
            "thumbnail": {
                "thumbnails": [
                    { "url": "//lh3.example.com/w120", "width": 120, "height": 120 },
                    { "url": "https://lh3.example.com/wide", "width": 1280, "height": 720 },
                    { "url": "https://lh3.example.com/w544", "width": 544, "height": 544 }
                ]
            }
        }
    });
    assert_eq!(
        best_thumbnail(&val).as_deref(),
        Some("https://lh3.example.com/w544")
    );
}

#[test]
fn parses_home_feed_fixture_with_two_row_and_list_items() {
    let payload = json!({
        "contents": {
            "singleColumnBrowseResultsRenderer": {
                "tabs": [{
                    "tabRenderer": {
                        "content": {
                            "sectionListRenderer": {
                                "continuations": [{
                                    "nextContinuationData": { "continuation": "NEXT_HOME_TOK" }
                                }],
                                "contents": [
                                    {
                                        "musicCarouselShelfRenderer": {
                                            "header": {
                                                "musicCarouselShelfBasicHeaderRenderer": {
                                                    "title": { "runs": [{ "text": "Quick picks" }] }
                                                }
                                            },
                                            "contents": [
                                                {
                                                    "musicResponsiveListItemRenderer": {
                                                        "playlistItemData": { "videoId": "vid123" },
                                                        "thumbnail": {
                                                            "musicThumbnailRenderer": {
                                                                "thumbnail": {
                                                                    "thumbnails": [{ "url": "https://img/1", "width": 226, "height": 226 }]
                                                                }
                                                            }
                                                        },
                                                        "flexColumns": [
                                                            {
                                                                "musicResponsiveListItemFlexColumnRenderer": {
                                                                    "text": { "runs": [{ "text": "Track One" }] }
                                                                }
                                                            },
                                                            {
                                                                "musicResponsiveListItemFlexColumnRenderer": {
                                                                    "text": {
                                                                        "runs": [
                                                                            {
                                                                                "text": "Artist A",
                                                                                "navigationEndpoint": {
                                                                                    "browseEndpoint": {
                                                                                        "browseId": "UC1",
                                                                                        "browseEndpointContextSupportedConfigs": {
                                                                                            "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" }
                                                                                        }
                                                                                    }
                                                                                }
                                                                            },
                                                                            { "text": " • " },
                                                                            {
                                                                                "text": "Album X",
                                                                                "navigationEndpoint": {
                                                                                    "browseEndpoint": {
                                                                                        "browseId": "MPREb_1",
                                                                                        "browseEndpointContextSupportedConfigs": {
                                                                                            "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ALBUM" }
                                                                                        }
                                                                                    }
                                                                                }
                                                                            }
                                                                        ]
                                                                    }
                                                                }
                                                            }
                                                        ],
                                                        "fixedColumns": [{
                                                            "musicResponsiveListItemFixedColumnRenderer": {
                                                                "text": { "runs": [{ "text": "3:21" }] }
                                                            }
                                                        }],
                                                        "menu": {
                                                            "menuRenderer": {
                                                                "topLevelButtons": [{
                                                                    "likeButtonRenderer": { "likeStatus": "LIKE" }
                                                                }]
                                                            }
                                                        }
                                                    }
                                                },
                                                {
                                                    "musicTwoRowItemRenderer": {
                                                        "title": { "runs": [{ "text": "Chill Mix" }] },
                                                        "subtitle": { "runs": [{ "text": "Playlist • 50 songs" }] },
                                                        "thumbnailRenderer": {
                                                            "musicThumbnailRenderer": {
                                                                "thumbnail": {
                                                                    "thumbnails": [{ "url": "https://img/2", "width": 544, "height": 544 }]
                                                                }
                                                            }
                                                        },
                                                        "navigationEndpoint": {
                                                            "browseEndpoint": { "browseId": "VLRDCLAK5uy_test" }
                                                        }
                                                    }
                                                }
                                            ]
                                        }
                                    }
                                ]
                            }
                        }
                    }
                }]
            }
        }
    });

    let feed = parse_home_feed_response(&payload);
    assert_eq!(feed.continuation.as_deref(), Some("NEXT_HOME_TOK"));
    assert_eq!(feed.sections.len(), 1);
    assert_eq!(feed.sections[0].title, "Quick picks");
    assert_eq!(feed.sections[0].items.len(), 2);

    match &feed.sections[0].items[0] {
        HomeItem::Track(t) => {
            assert_eq!(t.video_id, "vid123");
            assert_eq!(t.title, "Track One");
            assert_eq!(t.artists, vec!["Artist A"]);
            assert_eq!(t.album.as_deref(), Some("Album X"));
            assert_eq!(t.duration_secs, Some(201));
            assert_eq!(t.like_status, LikeStatus::Liked);
        }
        other => panic!("expected track, got {other:?}"),
    }

    match &feed.sections[0].items[1] {
        HomeItem::Playlist(p) => {
            assert_eq!(p.browse_id, "VLRDCLAK5uy_test");
            assert_eq!(p.playlist_id, "RDCLAK5uy_test");
            assert_eq!(p.track_count.as_deref(), Some("50 songs"));
        }
        other => panic!("expected playlist, got {other:?}"),
    }
}

#[test]
fn parses_library_playlists_and_skips_new_playlist_tile() {
    let payload = json!({
        "contents": {
            "singleColumnBrowseResultsRenderer": {
                "tabs": [{
                    "tabRenderer": {
                        "content": {
                            "sectionListRenderer": {
                                "contents": [{
                                    "gridRenderer": {
                                        "items": [
                                            {
                                                "musicTwoRowItemRenderer": {
                                                    "title": { "runs": [{ "text": "New playlist" }] },
                                                    "subtitle": { "runs": [{ "text": "" }] }
                                                }
                                            },
                                            {
                                                "musicTwoRowItemRenderer": {
                                                    "title": { "runs": [{ "text": "Gym Bangers" }] },
                                                    "subtitle": { "runs": [{ "text": "Playlist • 34 songs" }] },
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": { "browseId": "VLPL12345" }
                                                    }
                                                }
                                            }
                                        ]
                                    }
                                }]
                            }
                        }
                    }
                }]
            }
        }
    });

    let playlists = parse_library_playlists_response(&payload);
    assert_eq!(playlists.len(), 1);
    assert_eq!(playlists[0].title, "Gym Bangers");
    assert_eq!(playlists[0].browse_id, "VLPL12345");
    assert_eq!(playlists[0].playlist_id, "PL12345");
}

#[test]
fn parses_playlist_continuations_for_both_styles() {
    // Style 1: musicPlaylistShelfContinuation
    let style1 = json!({
        "continuationContents": {
            "musicPlaylistShelfContinuation": {
                "continuations": [{ "nextContinuationData": { "continuation": "TOK_2" } }],
                "contents": [{
                    "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": "v_cont_1" },
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Cont Song 1" }] } } },
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Band 1" }] } } }
                        ]
                    }
                }]
            }
        }
    });
    let d1 = parse_playlist_detail_response("VLLM", &style1, true);
    assert_eq!(d1.tracks.len(), 1);
    assert_eq!(d1.tracks[0].video_id, "v_cont_1");
    assert_eq!(d1.continuation.as_deref(), Some("TOK_2"));

    // Style 2: appendContinuationItemsAction + continuationItemRenderer
    let style2 = json!({
        "onResponseReceivedActions": [{
            "appendContinuationItemsAction": {
                "continuationItems": [
                    {
                        "musicResponsiveListItemRenderer": {
                            "playlistItemData": { "videoId": "v_cont_2" },
                            "flexColumns": [
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Cont Song 2" }] } } },
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Band 2" }] } } }
                            ]
                        }
                    },
                    {
                        "continuationItemRenderer": {
                            "continuationEndpoint": {
                                "continuationCommand": { "token": "TOK_3" }
                            }
                        }
                    }
                ]
            }
        }]
    });
    let d2 = parse_playlist_detail_response("VLLM", &style2, true);
    assert_eq!(d2.tracks.len(), 1);
    assert_eq!(d2.tracks[0].video_id, "v_cont_2");
    assert_eq!(d2.continuation.as_deref(), Some("TOK_3"));
}

#[test]
fn parses_search_top_result_and_shelves_and_filter_params() {
    assert_eq!(filter_params(SearchFilter::All), None);
    assert_eq!(
        filter_params(SearchFilter::Songs),
        Some("EgWKAQIIAWoSEAUQCRADEA4QChAEEBAQFRAR")
    );
    assert_eq!(
        filter_params(SearchFilter::Playlists),
        Some("EgeKAQQoAEABahIQBRAJEAMQDhAKEAQQEBAVEBE%3D")
    );

    let payload = json!({
        "contents": {
            "tabbedSearchResultsRenderer": {
                "tabs": [{
                    "tabRenderer": {
                        "content": {
                            "sectionListRenderer": {
                                "contents": [
                                    {
                                        "musicCardShelfRenderer": {
                                            "title": {
                                                "runs": [{
                                                    "text": "Instant Crush",
                                                    "navigationEndpoint": {
                                                        "watchEndpoint": { "videoId": "topVid" }
                                                    }
                                                }]
                                            },
                                            "subtitle": {
                                                "runs": [
                                                    { "text": "Song" },
                                                    { "text": " • " },
                                                    { "text": "Daft Punk" },
                                                    { "text": " • " },
                                                    { "text": "5:37" }
                                                ]
                                            }
                                        }
                                    },
                                    {
                                        "itemSectionRenderer": {
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "playlistItemData": { "videoId": "song_in_item_sec" },
                                                    "flexColumns": [
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Lose Yourself to Dance" }] } } },
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Daft Punk" }, { "text": " • " }, { "text": "5:53" }] } } }
                                                    ]
                                                }
                                            }]
                                        }
                                    },
                                    {
                                        "musicShelfRenderer": {
                                            "title": { "runs": [{ "text": "Songs" }] },
                                            "contents": [
                                                {
                                                    "musicResponsiveListItemRenderer": {
                                                        "playlistItemData": { "videoId": "song1" },
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Get Lucky" }] } } },
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Daft Punk" }, { "text": " • " }, { "text": "4:08" }] } } }
                                                        ]
                                                    }
                                                },
                                                {
                                                    "musicResponsiveListItemRenderer": {
                                                        "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_ram" } },
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Random Access Memories" }] } } },
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Album • Daft Punk • 2013" }] } } }
                                                        ]
                                                    }
                                                }
                                            ]
                                        }
                                    }
                                ]
                            }
                        }
                    }
                }]
            }
        }
    });

    let res = parse_search_response(&payload);
    assert!(matches!(res.top_result, Some(HomeItem::Track(ref t)) if t.video_id == "topVid"));
    assert_eq!(res.tracks.len(), 2);
    assert_eq!(res.tracks[0].video_id, "song_in_item_sec");
    assert_eq!(res.tracks[1].video_id, "song1");
    assert_eq!(res.tracks[1].duration_secs, Some(248));
    assert_eq!(res.playlists.len(), 1);
    assert_eq!(res.playlists[0].browse_id, "MPREb_ram");
}

#[test]
fn parses_account_menu_and_detects_expired_session() {
    let valid = json!({
        "actions": [{
            "openPopupAction": {
                "popup": {
                    "multiPageMenuRenderer": {
                        "header": {
                            "activeAccountHeaderRenderer": {
                                "accountName": { "runs": [{ "text": "Jane Doe" }] },
                                "channelHandle": { "simpleText": "@janedoe" },
                                "accountPhoto": {
                                    "thumbnails": [{ "url": "https://lh3.example.com/a.jpg", "width": 88, "height": 88 }]
                                }
                            }
                        }
                    }
                }
            }
        }]
    });
    let info = parse_account_menu_response(&valid).expect("valid account menu");
    assert_eq!(info.name, "Jane Doe");
    assert_eq!(info.handle.as_deref(), Some("@janedoe"));
    assert_eq!(info.avatar_url.as_deref(), Some("https://lh3.example.com/a.jpg"));

    let expired = json!({ "actions": [] });
    assert!(matches!(
        parse_account_menu_response(&expired),
        Err(YtmError::AuthRequired(_))
    ));
}

#[test]
fn parses_next_queue_and_selects_best_audio_format() {
    let next_payload = json!({
        "contents": {
            "singleColumnMusicWatchNextResultsRenderer": {
                "tabbedRenderer": {
                    "watchNextTabbedResultsRenderer": {
                        "tabs": [
                            {
                                "tabRenderer": {
                                    "title": "Up next",
                                    "content": {
                                        "musicQueueRenderer": {
                                            "content": {
                                                "playlistPanelRenderer": {
                                                    "contents": [{
                                                        "playlistPanelVideoRenderer": {
                                                            "videoId": "abc123",
                                                            "title": { "runs": [{ "text": "Song A" }] },
                                                            "longBylineText": { "runs": [{ "text": "Artist A" }] },
                                                            "lengthText": { "runs": [{ "text": "3:15" }] },
                                                            "selected": true
                                                        }
                                                    }]
                                                }
                                            }
                                        }
                                    }
                                }
                            },
                            {
                                "tabRenderer": {
                                    "title": "Lyrics",
                                    "endpoint": {
                                        "browseEndpoint": { "browseId": "MPLYt_test_123" }
                                    }
                                }
                            }
                        ]
                    }
                }
            }
        },
        "playerOverlays": {
            "playerOverlayRenderer": {
                "actions": [{
                    "likeButtonRenderer": { "likeStatus": "LIKE" }
                }]
            }
        }
    });

    let nq = parse_next_queue_response(&next_payload, "RDAMVMabc123");
    assert_eq!(nq.tracks.len(), 1);
    assert_eq!(nq.tracks[0].video_id, "abc123");
    assert_eq!(nq.tracks[0].duration_secs, Some(195));
    assert_eq!(nq.lyrics_browse_id.as_deref(), Some("MPLYt_test_123"));
    assert_eq!(nq.like_status, Some(LikeStatus::Liked));

    let player_payload = json!({
        "playabilityStatus": { "status": "OK" },
        "streamingData": {
            "adaptiveFormats": [
                {
                    "itag": 251,
                    "url": "https://rr1.googlevideo.com/opus",
                    "mimeType": "audio/webm; codecs=\"opus\"",
                    "bitrate": 160000
                },
                {
                    "itag": 140,
                    "url": "https://rr1.googlevideo.com/aac128",
                    "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                    "bitrate": 130000,
                    "contentLength": "3456789",
                    "approxDurationMs": "210000",
                    "initRange": { "start": "0", "end": "631" },
                    "indexRange": { "start": "632", "end": "1200" }
                },
                {
                    "itag": 141,
                    "signatureCipher": "s=abc&url=https://ciphered",
                    "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                    "bitrate": 256000
                }
            ]
        }
    });

    let profile = PlayerClientProfile::visionos();
    let stream = select_best_audio_stream(&player_payload, &profile).expect("select itag 140");
    assert_eq!(stream.itag, 140);
    assert_eq!(stream.user_agent, profile.user_agent);
    assert_eq!(stream.client_name, "VISIONOS");
    assert_eq!(stream.content_length, Some(3_456_789));
    assert_eq!(stream.duration_ms, Some(210_000));
    assert_eq!(stream.init_range, Some((0, 631)));
    assert_eq!(stream.index_range, Some((632, 1200)));
}

// ---------------------------------------------------------------------------
// Lyrics parsing and title cleaning tests
// ---------------------------------------------------------------------------

#[test]
fn cleans_track_titles_and_artist_names() {
    assert_eq!(
        clean_track_title("Blinding Lights (Official Video)"),
        "Blinding Lights"
    );
    assert_eq!(
        clean_track_title("Instant Crush [Official Audio] (feat. Julian Casablancas)"),
        "Instant Crush"
    );
    assert_eq!(
        clean_track_title("Starboy feat. Daft Punk - Explicit"),
        "Starboy"
    );
    assert_eq!(
        clean_track_title("Bohemian Rhapsody (Remastered 2011)"),
        "Bohemian Rhapsody"
    );
    assert_eq!(
        clean_track_title("Don't You (Forget About Me) [HD]"),
        "Don't You (Forget About Me)"
    );
    assert_eq!(clean_artist_name("Daft Punk - Topic"), "Daft Punk");
}

#[test]
fn parses_lrc_with_multi_tags_metadata_and_precision() {
    let lrc = "\
[ar:Daft Punk]
[ti:Around the World]
[al:Homework]
[00:25.125]Third chronologically after sort
[00:10.50][00:40.00]Chorus line
[00:15.2]Second line
[00:20]Whole second line
[00:30.00][Chorus] Keep bracketed text
";
    let lines = parse_lrc(lrc, Some(60_000));
    assert_eq!(lines.len(), 6);

    assert_eq!(lines[0].start_ms, 10_500);
    assert_eq!(lines[0].end_ms, 15_200);
    assert_eq!(lines[0].text, "Chorus line");

    assert_eq!(lines[1].start_ms, 15_200);
    assert_eq!(lines[1].end_ms, 20_000);
    assert_eq!(lines[1].text, "Second line");

    assert_eq!(lines[2].start_ms, 20_000);
    assert_eq!(lines[2].end_ms, 25_125);
    assert_eq!(lines[2].text, "Whole second line");

    assert_eq!(lines[3].start_ms, 25_125);
    assert_eq!(lines[3].end_ms, 30_000);
    assert_eq!(lines[3].text, "Third chronologically after sort");

    assert_eq!(lines[4].start_ms, 30_000);
    assert_eq!(lines[4].end_ms, 40_000);
    assert_eq!(lines[4].text, "[Chorus] Keep bracketed text");

    assert_eq!(lines[5].start_ms, 40_000);
    assert_eq!(lines[5].end_ms, 60_000);
    assert_eq!(lines[5].text, "Chorus line");
}

#[test]
fn parses_ytm_timed_lyrics_and_plain_fallback() {
    let timed = json!({
        "contents": {
            "elementRenderer": {
                "newElement": {
                    "type": {
                        "componentType": {
                            "model": {
                                "timedLyricsModel": {
                                    "lyricsData": {
                                        "timedLyricsData": [
                                            {
                                                "lyricLine": "First timed line",
                                                "cueRange": {
                                                    "startTimeMilliseconds": "12000",
                                                    "endTimeMilliseconds": "16500"
                                                }
                                            },
                                            {
                                                "lyricLine": "Second timed line",
                                                "cueRange": {
                                                    "startTimeMilliseconds": "17000",
                                                    "endTimeMilliseconds": "21500"
                                                }
                                            }
                                        ]
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    });

    let lines = parse_ytm_timed_lyrics_response(&timed, Some(180_000));
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].start_ms, 12_000);
    assert_eq!(lines[0].end_ms, 16_500);
    assert_eq!(lines[0].text, "First timed line");
    assert_eq!(lines[1].start_ms, 17_000);
    assert_eq!(lines[1].end_ms, 21_500);

    let plain = json!({
        "contents": {
            "sectionListRenderer": {
                "contents": [{
                    "musicDescriptionShelfRenderer": {
                        "description": { "runs": [{ "text": "Line 1\nLine 2" }] }
                    }
                }]
            }
        }
    });
    assert_eq!(
        parse_plain_lyrics_from_browse(&plain).as_deref(),
        Some("Line 1\nLine 2")
    );
}

#[tokio::test]
async fn guest_mode_enforces_auth_required_on_private_endpoints() {
    let client = YtmClient::new().expect("new client");
    assert!(!client.is_authenticated().await);
    assert!(client.account_info().await.is_none());

    assert!(matches!(
        client.get_liked_songs(None).await,
        Err(YtmError::AuthRequired(_))
    ));
    assert!(matches!(
        client.get_library_playlists().await,
        Err(YtmError::AuthRequired(_))
    ));
    assert!(matches!(
        client.rate_track("dQw4w9WgXcQ", LikeStatus::Liked).await,
        Err(YtmError::AuthRequired(_))
    ));
}

// ---------------------------------------------------------------------------
// Artist reference extraction, artist search, and ArtistDetail parsing tests
// ---------------------------------------------------------------------------

#[test]
fn extracts_artist_refs_preserving_order_and_unlinked_co_artists() {
    // Co-artists in one bullet segment: linked artist, unlinked guest, and untyped UC... link,
    // followed by an album segment and duration segment.
    let runs = json!([
        { "text": "Song" },
        { "text": " • " },
        {
            "text": "Daft Punk",
            "navigationEndpoint": {
                "browseEndpoint": {
                    "browseId": "UCRr1xG_2WIDs18a6cIiCxeA",
                    "browseEndpointContextSupportedConfigs": {
                        "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" }
                    }
                }
            }
        },
        { "text": ", " },
        { "text": "Unlinked Guest" },
        { "text": " & " },
        {
            "text": "Nile Rodgers",
            "navigationEndpoint": {
                "browseEndpoint": { "browseId": "UCThde8ccpEr6sP8dIHZ-ceQ" }
            }
        },
        { "text": " • " },
        {
            "text": "Random Access Memories",
            "navigationEndpoint": {
                "browseEndpoint": {
                    "browseId": "MPREb_K8qWMWVqXGi",
                    "browseEndpointContextSupportedConfigs": {
                        "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ALBUM" }
                    }
                }
            }
        },
        { "text": " • " },
        { "text": "6:10" }
    ]);

    let meta = parse_metadata_runs_with_refs(runs.as_array().unwrap());
    assert_eq!(
        meta.artists,
        vec!["Daft Punk", "Unlinked Guest", "Nile Rodgers"]
    );
    assert_eq!(
        meta.artist_refs,
        vec![
            ArtistRef {
                name: "Daft Punk".into(),
                browse_id: Some("UCRr1xG_2WIDs18a6cIiCxeA".into()),
            },
            ArtistRef {
                name: "Unlinked Guest".into(),
                browse_id: None,
            },
            ArtistRef {
                name: "Nile Rodgers".into(),
                browse_id: Some("UCThde8ccpEr6sP8dIHZ-ceQ".into()),
            },
        ]
    );
    assert_eq!(meta.album.as_deref(), Some("Random Access Memories"));
    assert_eq!(meta.duration_secs, Some(370));

    // Also verify Up-Next `longBylineText` extracts artist_refs.
    let next_payload = json!({
        "contents": {
            "singleColumnMusicWatchNextResultsRenderer": {
                "tabbedRenderer": {
                    "watchNextTabbedResultsRenderer": {
                        "tabs": [{
                            "tabRenderer": {
                                "title": "Up next",
                                "content": {
                                    "musicQueueRenderer": {
                                        "content": {
                                            "playlistPanelRenderer": {
                                                "contents": [{
                                                    "playlistPanelVideoRenderer": {
                                                        "videoId": "vid_next_1",
                                                        "title": { "runs": [{ "text": "Get Lucky" }] },
                                                        "longBylineText": { "runs": runs },
                                                        "lengthText": { "runs": [{ "text": "6:10" }] }
                                                    }
                                                }]
                                            }
                                        }
                                    }
                                }
                            }
                        }]
                    }
                }
            }
        }
    });
    let next = parse_next_queue_response(&next_payload, "RDAMVMvid_next_1");
    assert_eq!(next.tracks.len(), 1);
    assert_eq!(next.tracks[0].artist_refs, meta.artist_refs);

    // Also verify album page header backfills clickable artist_refs onto tracks omitting artist col.
    let album_payload = json!({
        "header": {
            "musicDetailHeaderRenderer": {
                "title": { "runs": [{ "text": "Discovery" }] },
                "subtitle": {
                    "runs": [
                        { "text": "Album" },
                        { "text": " • " },
                        {
                            "text": "Daft Punk",
                            "navigationEndpoint": {
                                "browseEndpoint": {
                                    "browseId": "UCRr1xG_2WIDs18a6cIiCxeA",
                                    "browseEndpointContextSupportedConfigs": {
                                        "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" }
                                    }
                                }
                            }
                        },
                        { "text": " • " },
                        { "text": "2001" }
                    ]
                }
            }
        },
        "contents": {
            "singleColumnBrowseResultsRenderer": {
                "tabs": [{
                    "tabRenderer": {
                        "content": {
                            "sectionListRenderer": {
                                "contents": [{
                                    "musicShelfRenderer": {
                                        "contents": [{
                                            "musicResponsiveListItemRenderer": {
                                                "playlistItemData": { "videoId": "one_more_time" },
                                                "flexColumns": [
                                                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "One More Time" }] } } }
                                                ]
                                            }
                                        }]
                                    }
                                }]
                            }
                        }
                    }
                }]
            }
        }
    });
    let album = parse_playlist_detail_response("MPREb_discovery", &album_payload, false);
    assert_eq!(album.tracks.len(), 1);
    assert_eq!(
        album.tracks[0].artist_refs,
        vec![ArtistRef {
            name: "Daft Punk".into(),
            browse_id: Some("UCRr1xG_2WIDs18a6cIiCxeA".into()),
        }]
    );
}

#[test]
fn parses_search_artists_from_card_shelf_and_list_shelves() {
    let payload = json!({
        "contents": {
            "tabbedSearchResultsRenderer": {
                "tabs": [{
                    "tabRenderer": {
                        "content": {
                            "sectionListRenderer": {
                                "contents": [
                                    {
                                        "musicCardShelfRenderer": {
                                            "title": {
                                                "runs": [{
                                                    "text": "Daft Punk",
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": {
                                                            "browseId": "UCRr1xG_2WIDs18a6cIiCxeA",
                                                            "browseEndpointContextSupportedConfigs": {
                                                                "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" }
                                                            }
                                                        }
                                                    }
                                                }]
                                            },
                                            "subtitle": {
                                                "runs": [
                                                    { "text": "Artist" },
                                                    { "text": " • " },
                                                    { "text": "66.3M monthly audience" }
                                                ]
                                            },
                                            "thumbnail": {
                                                "musicThumbnailRenderer": {
                                                    "thumbnail": {
                                                        "thumbnails": [{ "url": "https://img/daft_card", "width": 226, "height": 226 }]
                                                    }
                                                }
                                            },
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "playlistItemData": { "videoId": "khnokW3Mw24" },
                                                    "flexColumns": [
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Instant Crush" }] } } },
                                                        {
                                                            "musicResponsiveListItemFlexColumnRenderer": {
                                                                "text": {
                                                                    "runs": [{
                                                                        "text": "Daft Punk",
                                                                        "navigationEndpoint": {
                                                                            "browseEndpoint": {
                                                                                "browseId": "UCRr1xG_2WIDs18a6cIiCxeA",
                                                                                "browseEndpointContextSupportedConfigs": {
                                                                                    "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" }
                                                                                }
                                                                            }
                                                                        }
                                                                    }]
                                                                }
                                                            }
                                                        }
                                                    ]
                                                }
                                            }]
                                        }
                                    },
                                    {
                                        "musicShelfRenderer": {
                                            "title": { "runs": [{ "text": "Artists" }] },
                                            "contents": [
                                                {
                                                    "musicResponsiveListItemRenderer": {
                                                        "navigationEndpoint": {
                                                            "browseEndpoint": {
                                                                "browseId": "UC3V5kzHK2r4rbbXlf4OpFmw",
                                                                "browseEndpointContextSupportedConfigs": {
                                                                    "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" }
                                                                }
                                                            }
                                                        },
                                                        "thumbnail": {
                                                            "musicThumbnailRenderer": {
                                                                "thumbnail": {
                                                                    "thumbnails": [{ "url": "https://img/kavinsky", "width": 120, "height": 120 }]
                                                                }
                                                            }
                                                        },
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Kavinsky" }] } } },
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist • 12M monthly audience" }] } } }
                                                        ]
                                                    }
                                                },
                                                {
                                                    "musicResponsiveListItemRenderer": {
                                                        "navigationEndpoint": {
                                                            "browseEndpoint": { "browseId": "UC_untyped_artist" }
                                                        },
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Justice" }] } } },
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist" }] } } }
                                                        ]
                                                    }
                                                },
                                                {
                                                    "musicResponsiveListItemRenderer": {
                                                        "navigationEndpoint": {
                                                            "browseEndpoint": {
                                                                "browseId": "UC_user_profile_skip",
                                                                "browseEndpointContextSupportedConfigs": {
                                                                    "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_USER_CHANNEL" }
                                                                }
                                                            }
                                                        },
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Random Profile" }] } } },
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Profile" }] } } }
                                                        ]
                                                    }
                                                }
                                            ]
                                        }
                                    }
                                ]
                            }
                        }
                    }
                }]
            }
        }
    });

    let res = parse_search_response(&payload);
    assert!(
        res.top_result.is_none(),
        "artist card shelf must populate top_artist, not top_result"
    );
    let top_artist = res.top_artist.as_ref().expect("top_artist");
    assert_eq!(top_artist.browse_id, "UCRr1xG_2WIDs18a6cIiCxeA");
    assert_eq!(top_artist.name, "Daft Punk");
    assert_eq!(top_artist.subtitle, "Artist • 66.3M monthly audience");
    assert_eq!(
        top_artist.thumbnail_url.as_deref(),
        Some("https://img/daft_card")
    );

    assert_eq!(res.tracks.len(), 1);
    assert_eq!(res.tracks[0].video_id, "khnokW3Mw24");
    assert_eq!(
        res.tracks[0].artist_refs[0].browse_id.as_deref(),
        Some("UCRr1xG_2WIDs18a6cIiCxeA")
    );

    assert_eq!(res.artists.len(), 2);
    assert_eq!(res.artists[0].name, "Kavinsky");
    assert_eq!(res.artists[0].browse_id, "UC3V5kzHK2r4rbbXlf4OpFmw");
    assert_eq!(res.artists[1].name, "Justice");
    assert_eq!(res.artists[1].browse_id, "UC_untyped_artist");
    assert!(
        res.playlists.is_empty(),
        "user profile channel must not leak into playlists"
    );

    // Best-match resolution logic
    assert_eq!(
        pick_best_artist_browse_id(&res, "daft punk").as_deref(),
        Some("UCRr1xG_2WIDs18a6cIiCxeA")
    );
    assert_eq!(
        pick_best_artist_browse_id(&res, "kavinsky").as_deref(),
        Some("UC3V5kzHK2r4rbbXlf4OpFmw")
    );
    let list_only = SearchResults {
        artists: vec![
            ArtistSummary {
                browse_id: "UC_first".into(),
                name: "Other".into(),
                ..ArtistSummary::default()
            },
            ArtistSummary {
                browse_id: "UC_exact".into(),
                name: "Target Artist".into(),
                ..ArtistSummary::default()
            },
        ],
        ..SearchResults::default()
    };
    assert_eq!(
        pick_best_artist_browse_id(&list_only, "target artist").as_deref(),
        Some("UC_exact")
    );
    assert_eq!(
        pick_best_artist_browse_id(&list_only, "non matching").as_deref(),
        Some("UC_first")
    );
}

#[test]
fn parses_artist_detail_immersive_and_visual_headers() {
    let top_songs_section = json!({
        "musicShelfRenderer": {
            "title": { "runs": [{ "text": "Top songs" }] },
            "bottomEndpoint": {
                "browseEndpoint": { "browseId": "VLOLAK5uy_top_songs" }
            },
            "contents": [
                {
                    "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": "song_with_coartist" },
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Instant Crush" }] } } },
                            {
                                "musicResponsiveListItemFlexColumnRenderer": {
                                    "text": {
                                        "runs": [
                                            {
                                                "text": "Daft Punk",
                                                "navigationEndpoint": {
                                                    "browseEndpoint": {
                                                        "browseId": "UCRr1xG_2WIDs18a6cIiCxeA",
                                                        "browseEndpointContextSupportedConfigs": {
                                                            "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" }
                                                        }
                                                    }
                                                }
                                            },
                                            { "text": " & " },
                                            {
                                                "text": "Julian Casablancas",
                                                "navigationEndpoint": {
                                                    "browseEndpoint": {
                                                        "browseId": "UCWhpbdGLnR8XtXLr0yl2nYA",
                                                        "browseEndpointContextSupportedConfigs": {
                                                            "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" }
                                                        }
                                                    }
                                                }
                                            }
                                        ]
                                    }
                                }
                            },
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "1.2B plays" }] } } },
                            {
                                "musicResponsiveListItemFlexColumnRenderer": {
                                    "text": {
                                        "runs": [{
                                            "text": "Random Access Memories",
                                            "navigationEndpoint": {
                                                "browseEndpoint": {
                                                    "browseId": "MPREb_ram",
                                                    "browseEndpointContextSupportedConfigs": {
                                                        "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ALBUM" }
                                                    }
                                                }
                                            }
                                        }]
                                    }
                                }
                            }
                        ]
                    }
                },
                {
                    "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": "song_missing_artist" },
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Aerodynamic" }] } } }
                        ]
                    }
                }
            ]
        }
    });

    let albums_section = json!({
        "musicCarouselShelfRenderer": {
            "header": {
                "musicCarouselShelfBasicHeaderRenderer": {
                    "title": { "runs": [{ "text": "Albums" }] }
                }
            },
            "contents": [{
                "musicTwoRowItemRenderer": {
                    "title": { "runs": [{ "text": "Random Access Memories" }] },
                    "subtitle": { "runs": [{ "text": "2013" }] },
                    "thumbnailRenderer": {
                        "musicThumbnailRenderer": {
                            "thumbnail": { "thumbnails": [{ "url": "https://img/ram", "width": 544, "height": 544 }] }
                        }
                    },
                    "navigationEndpoint": {
                        "browseEndpoint": {
                            "browseId": "MPREb_ram",
                            "browseEndpointContextSupportedConfigs": {
                                "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ALBUM" }
                            }
                        }
                    }
                }
            }]
        }
    });

    let singles_section = json!({
        "musicCarouselShelfRenderer": {
            "header": {
                "musicCarouselShelfBasicHeaderRenderer": {
                    "title": { "runs": [{ "text": "Singles & EPs" }] }
                }
            },
            "contents": [{
                "musicTwoRowItemRenderer": {
                    "title": { "runs": [{ "text": "Get Lucky (Radio Edit)" }] },
                    "subtitle": { "runs": [{ "text": "Single • 2013" }] },
                    "navigationEndpoint": {
                        "browseEndpoint": {
                            "browseId": "MPREb_single1",
                            "browseEndpointContextSupportedConfigs": {
                                "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ALBUM" }
                            }
                        }
                    }
                }
            }]
        }
    });

    let videos_section = json!({
        "musicCarouselShelfRenderer": {
            "header": {
                "musicCarouselShelfBasicHeaderRenderer": {
                    "title": { "runs": [{ "text": "Videos" }] }
                }
            },
            "contents": [{
                "musicTwoRowItemRenderer": {
                    "title": { "runs": [{ "text": "Around the World (Video)" }] },
                    "subtitle": { "runs": [{ "text": "Daft Punk • 200M views" }] },
                    "navigationEndpoint": { "watchEndpoint": { "videoId": "vid_ignore" } }
                }
            }]
        }
    });

    let featured_section = json!({
        "musicCarouselShelfRenderer": {
            "header": {
                "musicCarouselShelfBasicHeaderRenderer": {
                    "title": { "runs": [{ "text": "Featured on" }] }
                }
            },
            "contents": [{
                "musicTwoRowItemRenderer": {
                    "title": { "runs": [{ "text": "Presenting Daft Punk" }] },
                    "subtitle": { "runs": [{ "text": "Playlist • YouTube Music" }] },
                    "navigationEndpoint": {
                        "browseEndpoint": {
                            "browseId": "VLRDCLAK_presenting",
                            "browseEndpointContextSupportedConfigs": {
                                "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_PLAYLIST" }
                            }
                        }
                    }
                }
            }]
        }
    });

    let related_section = json!({
        "musicCarouselShelfRenderer": {
            "header": {
                "musicCarouselShelfBasicHeaderRenderer": {
                    "title": { "runs": [{ "text": "Fans might also like" }] }
                }
            },
            "contents": [
                {
                    "musicTwoRowItemRenderer": {
                        "title": { "runs": [{ "text": "Mr. Oizo" }] },
                        "subtitle": { "runs": [{ "text": "28.3K subscribers" }] },
                        "thumbnailRenderer": {
                            "musicThumbnailRenderer": {
                                "thumbnail": { "thumbnails": [{ "url": "https://img/oizo", "width": 226, "height": 226 }] }
                            }
                        },
                        "navigationEndpoint": {
                            "browseEndpoint": {
                                "browseId": "UCkjEqPY4fcDZFYER-rF8kmA",
                                "browseEndpointContextSupportedConfigs": {
                                    "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" }
                                }
                            }
                        }
                    }
                },
                {
                    "musicTwoRowItemRenderer": {
                        "title": { "runs": [{ "text": "Daft Punk" }] },
                        "subtitle": { "runs": [{ "text": "7.23M subscribers" }] },
                        "navigationEndpoint": {
                            "browseEndpoint": {
                                "browseId": "UCRr1xG_2WIDs18a6cIiCxeA",
                                "browseEndpointContextSupportedConfigs": {
                                    "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" }
                                }
                            }
                        }
                    }
                }
            ]
        }
    });

    let immersive_payload = json!({
        "header": {
            "musicImmersiveHeaderRenderer": {
                "title": { "runs": [{ "text": "Daft Punk" }] },
                "description": { "runs": [{ "text": "French electronic music duo." }] },
                "subscriptionButton": {
                    "subscribeButtonRenderer": {
                        "subscriberCountText": { "runs": [{ "text": "7.23M" }] }
                    }
                },
                "thumbnail": {
                    "musicThumbnailRenderer": {
                        "thumbnail": {
                            "thumbnails": [
                                { "url": "https://img/banner_small", "width": 540, "height": 225 },
                                { "url": "https://img/banner_large", "width": 1080, "height": 450 }
                            ]
                        }
                    }
                }
            }
        },
        "microformat": {
            "microformatDataRenderer": {
                "thumbnail": {
                    "thumbnails": [
                        { "url": "https://img/avatar_544", "width": 544, "height": 544 }
                    ]
                }
            }
        },
        "contents": {
            "singleColumnBrowseResultsRenderer": {
                "tabs": [{
                    "tabRenderer": {
                        "content": {
                            "sectionListRenderer": {
                                "contents": [
                                    top_songs_section,
                                    albums_section,
                                    singles_section,
                                    videos_section,
                                    featured_section,
                                    related_section
                                ]
                            }
                        }
                    }
                }]
            }
        }
    });

    let artist = parse_artist_detail_response("UCRr1xG_2WIDs18a6cIiCxeA", &immersive_payload);
    assert_eq!(artist.browse_id, "UCRr1xG_2WIDs18a6cIiCxeA");
    assert_eq!(artist.name, "Daft Punk");
    assert_eq!(
        artist.description.as_deref(),
        Some("French electronic music duo.")
    );
    assert_eq!(artist.subscribers.as_deref(), Some("7.23M subscribers"));
    assert_eq!(
        artist.banner_url.as_deref(),
        Some("https://img/banner_large")
    );
    assert_eq!(
        artist.thumbnail_url.as_deref(),
        Some("https://img/avatar_544")
    );
    assert_eq!(
        artist.top_songs_browse_id.as_deref(),
        Some("VLOLAK5uy_top_songs")
    );
    assert_eq!(artist.top_songs.len(), 2);
    assert_eq!(artist.top_songs[0].artist_refs.len(), 2);
    assert_eq!(
        artist.top_songs[0].artist_refs[1].browse_id.as_deref(),
        Some("UCWhpbdGLnR8XtXLr0yl2nYA")
    );
    // Backfilled artist ref when track omitted artist column
    assert_eq!(artist.top_songs[1].artists, vec!["Daft Punk"]);
    assert_eq!(
        artist.top_songs[1].artist_refs,
        vec![ArtistRef {
            name: "Daft Punk".into(),
            browse_id: Some("UCRr1xG_2WIDs18a6cIiCxeA".into()),
        }]
    );

    assert_eq!(artist.albums.len(), 1);
    assert_eq!(artist.albums[0].browse_id, "MPREb_ram");
    assert_eq!(artist.albums[0].subtitle, "2013");
    assert_eq!(artist.albums[0].artist_refs.len(), 1);

    assert_eq!(artist.singles.len(), 1);
    assert_eq!(artist.singles[0].browse_id, "MPREb_single1");

    assert_eq!(artist.related_artists.len(), 1);
    assert_eq!(artist.related_artists[0].name, "Mr. Oizo");
    assert_eq!(
        artist.related_artists[0].browse_id,
        "UCkjEqPY4fcDZFYER-rF8kmA"
    );

    // Visual header variant + description shelf fallback + title-run top_songs_browse_id
    let visual_payload = json!({
        "header": {
            "musicVisualHeaderRenderer": {
                "title": { "runs": [{ "text": "Indie Visual Artist" }] },
                "subscriptionButton": {
                    "subscribeButtonRenderer": {
                        "longSubscriberCountText": { "runs": [{ "text": "42K subscribers" }] }
                    }
                },
                "foregroundThumbnail": {
                    "musicThumbnailRenderer": {
                        "thumbnail": { "thumbnails": [{ "url": "https://img/vis_avatar", "width": 544, "height": 544 }] }
                    }
                },
                "thumbnail": {
                    "musicThumbnailRenderer": {
                        "thumbnail": { "thumbnails": [{ "url": "https://img/vis_banner", "width": 1280, "height": 400 }] }
                    }
                }
            }
        },
        "contents": {
            "singleColumnBrowseResultsRenderer": {
                "tabs": [{
                    "tabRenderer": {
                        "content": {
                            "sectionListRenderer": {
                                "contents": [
                                    {
                                        "musicShelfRenderer": {
                                            "title": {
                                                "runs": [{
                                                    "text": "Songs",
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": { "browseId": "VLOLAK5uy_vis_all" }
                                                    }
                                                }]
                                            },
                                            "contents": []
                                        }
                                    },
                                    {
                                        "musicDescriptionShelfRenderer": {
                                            "description": { "runs": [{ "text": "Bio from about shelf." }] }
                                        }
                                    }
                                ]
                            }
                        }
                    }
                }]
            }
        }
    });

    let vis = parse_artist_detail_response("UC_visual_1", &visual_payload);
    assert_eq!(vis.name, "Indie Visual Artist");
    assert_eq!(vis.subscribers.as_deref(), Some("42K subscribers"));
    assert_eq!(vis.thumbnail_url.as_deref(), Some("https://img/vis_avatar"));
    assert_eq!(vis.banner_url.as_deref(), Some("https://img/vis_banner"));
    assert_eq!(
        vis.description.as_deref(),
        Some("Bio from about shelf.")
    );
    assert_eq!(
        vis.top_songs_browse_id.as_deref(),
        Some("VLOLAK5uy_vis_all")
    );
}

// ---------------------------------------------------------------------------
// Live integration smoke test (run via `cargo test -p ytm-api -- --ignored --nocapture`)
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "live network smoke test against YouTube Music InnerTube & LRCLIB"]
async fn live_smoke_test_end_to_end() {
    let client = YtmClient::new().expect("client creation");

    // 1. Home feed (guest) + continuation pagination
    let home = client.get_home(None).await.expect("live get_home");
    println!(
        "[live] get_home: {} sections, continuation={}",
        home.sections.len(),
        home.continuation.is_some()
    );
    assert!(!home.sections.is_empty(), "home sections should be non-empty");
    if let Some(ref cont) = home.continuation {
        let home_page2 = client
            .get_home(Some(cont))
            .await
            .expect("live get_home continuation");
        println!(
            "[live] get_home(continuation): {} sections, next_cont={}",
            home_page2.sections.len(),
            home_page2.continuation.is_some()
        );
        assert!(
            !home_page2.sections.is_empty(),
            "home continuation should yield more sections"
        );
    }

    // 2. Explore feed (guest)
    let explore = client.get_explore().await.expect("live get_explore");
    println!("[live] get_explore: {} sections", explore.sections.len());
    assert!(
        !explore.sections.is_empty(),
        "explore sections should be non-empty"
    );

    // 3a. Search (All) verifying Top Result + playlists/albums + get_playlist
    let search_all = client
        .search("Daft Punk Random Access Memories", SearchFilter::All)
        .await
        .expect("live search (All)");
    println!(
        "[live] search(All): top_result={:?}, {} tracks, {} playlists",
        search_all.top_result.is_some(),
        search_all.tracks.len(),
        search_all.playlists.len()
    );
    assert!(
        search_all.top_result.is_some(),
        "search(All) should return a Top Result"
    );
    assert!(
        !search_all.tracks.is_empty() && !search_all.playlists.is_empty(),
        "search(All) should parse itemSectionRenderer tracks and playlists"
    );

    let search_playlists = client
        .search("Daft Punk", SearchFilter::Playlists)
        .await
        .expect("live search (Playlists)");
    println!(
        "[live] search(Playlists): {} playlists",
        search_playlists.playlists.len()
    );
    assert!(
        !search_playlists.playlists.is_empty(),
        "search(Playlists) should return playlists"
    );

    let first_pl = &search_playlists.playlists[0];
    let pl_detail = client
        .get_playlist(&first_pl.browse_id, None)
        .await
        .expect("live get_playlist");
    println!(
        "[live] get_playlist({}): title={:?} tracks={} cont={}",
        first_pl.browse_id,
        pl_detail.title,
        pl_detail.tracks.len(),
        pl_detail.continuation.is_some()
    );
    assert!(
        !pl_detail.tracks.is_empty(),
        "live playlist should contain tracks"
    );

    // 3b. Search (Songs filter)
    let search = client
        .search("Daft Punk Instant Crush", SearchFilter::Songs)
        .await
        .expect("live search");
    println!(
        "[live] search: {} tracks, {} playlists, top_result={}",
        search.tracks.len(),
        search.playlists.len(),
        search.top_result.is_some()
    );
    assert!(!search.tracks.is_empty(), "search should return tracks");
    let chosen_track = search.tracks[0].clone();
    println!(
        "[live] chosen track: id={} title={:?} artists={:?} dur={:?}",
        chosen_track.video_id, chosen_track.title, chosen_track.artists, chosen_track.duration_secs
    );

    // 4. Next queue + lyrics browse ID
    let next = client
        .get_next_queue(&chosen_track.video_id, chosen_track.playlist_id.as_deref())
        .await
        .expect("live get_next_queue");
    println!(
        "[live] get_next_queue: {} tracks, lyrics_browse_id={:?}, like_status={:?}",
        next.tracks.len(),
        next.lyrics_browse_id,
        next.like_status
    );
    assert!(!next.tracks.is_empty(), "next queue should have tracks");
    assert!(
        next.lyrics_browse_id.is_some(),
        "popular song should expose MPLYt lyrics browse ID"
    );

    // 5. Resolve audio stream + verify real HTTP 206 Range fetch (head + mid-file!)
    let stream = client
        .resolve_audio_stream(&chosen_track.video_id, false)
        .await
        .expect("live resolve_audio_stream");
    println!(
        "[live] resolve_audio_stream: client={} itag={} mime={} len={:?} dur_ms={:?} init={:?} index={:?}",
        stream.client_name,
        stream.itag,
        stream.mime_type,
        stream.content_length,
        stream.duration_ms,
        stream.init_range,
        stream.index_range
    );
    assert!(
        matches!(stream.itag, 139..=141),
        "expected AAC MP4 itag 141/140/139, got {}",
        stream.itag
    );

    let http = reqwest::Client::new();
    let head_resp = http
        .get(&stream.url)
        .header(reqwest::header::USER_AGENT, &stream.user_agent)
        .header(reqwest::header::RANGE, "bytes=0-65535")
        .send()
        .await
        .expect("HTTP 206 head range request");
    assert_eq!(
        head_resp.status().as_u16(),
        206,
        "head byte range must return 206 Partial Content"
    );
    let head_bytes = head_resp.bytes().await.expect("head bytes");
    assert_eq!(head_bytes.len(), 65_536);

    if let Some(total_len) = stream.content_length.filter(|&l| l > 1_048_576) {
        let mid_start = total_len / 2;
        let mid_end = (mid_start + 65_535).min(total_len - 1);
        let mid_resp = http
            .get(&stream.url)
            .header(reqwest::header::USER_AGENT, &stream.user_agent)
            .header(
                reqwest::header::RANGE,
                format!("bytes={mid_start}-{mid_end}"),
            )
            .send()
            .await
            .expect("HTTP 206 mid-file range request");
        assert_eq!(
            mid_resp.status().as_u16(),
            206,
            "mid-file byte range must return 206 Partial Content (no 403 PO-token failure)"
        );
        let mid_bytes = mid_resp.bytes().await.expect("mid bytes");
        assert_eq!(mid_bytes.len() as u64, mid_end - mid_start + 1);
        println!(
            "[live] HTTP 206 verified: head=65536B + mid({mid_start}-{mid_end})={}B",
            mid_bytes.len()
        );
    }

    // 6a. Live lyrics with YTM MPLYt browse ID (primary ANDROID_MUSIC timed lyrics)
    let ytm_lyrics = client
        .get_lyrics(&chosen_track, next.lyrics_browse_id.as_deref())
        .await
        .expect("live get_lyrics (YTM)");
    match &ytm_lyrics {
        Lyrics::Synced { lines, source } => {
            println!(
                "[live] get_lyrics(YTM): Synced ({source:?}) with {} lines; first={:?}",
                lines.len(),
                lines.first()
            );
            assert!(!lines.is_empty());
        }
        other => panic!("expected Synced lyrics from YTM/LRCLIB, got {other:?}"),
    }

    // 6b. Live lyrics via LRCLIB fallback (no MPLYt browse ID passed)
    let lrclib_track = Track {
        video_id: chosen_track.video_id.clone(),
        title: "Instant Crush (Official Video) (feat. Julian Casablancas)".into(),
        artists: vec!["Daft Punk - Topic".into()],
        duration_secs: chosen_track.duration_secs.or(Some(337)),
        ..Track::default()
    };
    let lrclib_lyrics = client
        .get_lyrics(&lrclib_track, None)
        .await
        .expect("live get_lyrics (LRCLIB)");
    match &lrclib_lyrics {
        Lyrics::Synced { lines, source } => {
            println!(
                "[live] get_lyrics(LRCLIB): Synced ({source:?}) with {} lines; first={:?}",
                lines.len(),
                lines.first()
            );
            assert_eq!(*source, LyricsSource::LrcLib);
            assert!(!lines.is_empty());
        }
        other => panic!("expected Synced lyrics from LRCLIB, got {other:?}"),
    }
}

#[tokio::test]
#[ignore = "live network smoke test verifying clickable artist refs, artist search, and ArtistDetail"]
async fn live_smoke_test_artist_lookup_and_page() {
    let client = YtmClient::new().expect("client creation");

    // 1. Search Songs for "Daft Punk" and verify a real UC... browse_id in track.artist_refs
    let songs_res = client
        .search("Daft Punk Instant Crush", SearchFilter::Songs)
        .await
        .expect("live search (Songs)");
    assert!(!songs_res.tracks.is_empty(), "songs search should return tracks");
    let song_artist_ref = songs_res.tracks[0]
        .artist_refs
        .iter()
        .find(|r| {
            r.name.eq_ignore_ascii_case("Daft Punk")
                && r.browse_id.as_deref().is_some_and(|id| id.starts_with("UC"))
        })
        .expect("song track should have Daft Punk artist_ref with UC... browse_id");
    let song_uc_id = song_artist_ref.browse_id.as_deref().unwrap();
    println!(
        "[live-artist] song.artist_refs: {:?} -> UC={song_uc_id}",
        songs_res.tracks[0].artist_refs
    );

    // 2. Search Artists for "Daft Punk" and verify real UC... browse_id
    let artists_res = client
        .search("Daft Punk", SearchFilter::Artists)
        .await
        .expect("live search (Artists)");
    println!(
        "[live-artist] search(Artists): top_artist={:?}, {} artists (first={:?})",
        artists_res.top_artist.as_ref().map(|a| (&a.name, &a.browse_id)),
        artists_res.artists.len(),
        artists_res.artists.first().map(|a| (&a.name, &a.browse_id))
    );
    let search_artist_uc = artists_res
        .top_artist
        .as_ref()
        .map(|a| a.browse_id.as_str())
        .or_else(|| artists_res.artists.first().map(|a| a.browse_id.as_str()))
        .expect("SearchFilter::Artists must return at least one artist");
    assert!(
        search_artist_uc.starts_with("UC"),
        "expected UC... browse_id from artist search, got {search_artist_uc}"
    );

    // 3. Search All for "Daft Punk" and verify top_artist + artists
    let all_res = client
        .search("Daft Punk", SearchFilter::All)
        .await
        .expect("live search (All)");
    println!(
        "[live-artist] search(All): top_artist={:?}, {} artists, {} tracks",
        all_res.top_artist.as_ref().map(|a| (&a.name, &a.browse_id)),
        all_res.artists.len(),
        all_res.tracks.len()
    );
    assert!(
        all_res
            .top_artist
            .as_ref()
            .is_some_and(|a| a.browse_id.starts_with("UC")),
        "search(All) for 'Daft Punk' should populate top_artist with UC... browse_id"
    );

    // 4. resolve_artist_browse_id (including " - Topic" suffix cleanup)
    let resolved_uc = client
        .resolve_artist_browse_id("Daft Punk - Topic")
        .await
        .expect("live resolve_artist_browse_id")
        .expect("expected Some(UC...) for Daft Punk");
    println!("[live-artist] resolve_artist_browse_id('Daft Punk - Topic') = {resolved_uc}");
    assert!(resolved_uc.starts_with("UC"));

    // 5. Full Artist Page via get_artist
    let artist = client
        .get_artist(song_uc_id)
        .await
        .expect("live get_artist");
    println!(
        "[live-artist] get_artist({song_uc_id}): name={:?} subs={:?} thumb={} banner={} top_songs={} top_songs_bid={:?} albums={} singles={} related={}",
        artist.name,
        artist.subscribers,
        artist.thumbnail_url.is_some(),
        artist.banner_url.is_some(),
        artist.top_songs.len(),
        artist.top_songs_browse_id,
        artist.albums.len(),
        artist.singles.len(),
        artist.related_artists.len()
    );
    assert_eq!(artist.name, "Daft Punk");
    assert!(artist.subscribers.is_some(), "artist subscribers should be populated");
    assert!(artist.thumbnail_url.is_some(), "artist thumbnail_url should be populated");
    assert!(artist.banner_url.is_some(), "artist banner_url should be populated");
    assert!(!artist.top_songs.is_empty(), "artist top_songs should be non-empty");
    assert!(
        artist.top_songs.iter().all(|t| !t.artist_refs.is_empty()),
        "every top song should have artist_refs populated"
    );
    assert!(!artist.albums.is_empty(), "artist albums should be non-empty");
    assert!(!artist.singles.is_empty(), "artist singles should be non-empty");
    assert!(
        !artist.related_artists.is_empty(),
        "artist related_artists should be non-empty"
    );

    // 6. Click one of the artist's albums via get_playlist and confirm it loads tracks with artist_refs
    let first_album = &artist.albums[0];
    let album_detail = client
        .get_playlist(&first_album.browse_id, None)
        .await
        .expect("live get_playlist on artist album");
    println!(
        "[live-artist] album get_playlist({}): title={:?} tracks={} first_track_refs={:?}",
        first_album.browse_id,
        album_detail.title,
        album_detail.tracks.len(),
        album_detail.tracks.first().map(|t| &t.artist_refs)
    );
    assert!(
        !album_detail.tracks.is_empty(),
        "artist album should load tracks via get_playlist"
    );
    assert!(
        !album_detail.tracks[0].artist_refs.is_empty(),
        "album track should have clickable artist_refs"
    );

    // 7. Click "See all songs" via top_songs_browse_id if available
    if let Some(ref top_bid) = artist.top_songs_browse_id {
        let all_songs = client
            .get_playlist(top_bid, None)
            .await
            .expect("live get_playlist on top_songs_browse_id");
        println!(
            "[live-artist] top_songs_browse_id({top_bid}): title={:?} tracks={}",
            all_songs.title,
            all_songs.tracks.len()
        );
        assert!(
            !all_songs.tracks.is_empty(),
            "top_songs_browse_id playlist should return tracks"
        );
    }
}

#[tokio::test]
#[ignore = "live network smoke test verifying authenticated WEB_REMIX stream deciphering & HTTP 206 playback"]
async fn live_smoke_test_authenticated_playback() {
    let client = YtmClient::new().expect("client creation");
    let account = client
        .load_saved_session()
        .await
        .expect("load_saved_session")
        .expect("saved session.json required for live authenticated playback test");
    println!(
        "[live-auth] signed in as {:?} ({:?})",
        account.name, account.handle
    );

    let http = reqwest::Client::new();
    for (idx, video_id) in ["khnokW3Mw24", "dQw4w9WgXcQ"].into_iter().enumerate() {
        let force_refresh = idx == 1;
        let t0 = std::time::Instant::now();
        let stream = client
            .resolve_audio_stream(video_id, force_refresh)
            .await
            .expect("live authenticated resolve_audio_stream");
        println!(
            "[live-auth] {video_id} (force_refresh={force_refresh}) resolved in {:?}: client={} itag={} mime={} len={:?}",
            t0.elapsed(),
            stream.client_name,
            stream.itag,
            stream.mime_type,
            stream.content_length
        );
        assert!(
            matches!(stream.itag, 139..=141),
            "expected AAC MP4 itag 141/140/139, got {}",
            stream.itag
        );

        let head_resp = http
            .get(&stream.url)
            .header(reqwest::header::USER_AGENT, &stream.user_agent)
            .header(reqwest::header::RANGE, "bytes=0-65535")
            .send()
            .await
            .expect("head range request");
        assert_eq!(head_resp.status().as_u16(), 206, "head must return 206");
        let head_bytes = head_resp.bytes().await.expect("head bytes");
        assert_eq!(head_bytes.len(), 65_536);
        assert_eq!(&head_bytes[4..8], b"ftyp", "head chunk should be MP4 ftyp box");

        let total_len = stream
            .content_length
            .expect("audio stream should expose content_length");
        for frac in [0.5_f64, 0.95_f64] {
            let start = ((total_len as f64) * frac) as u64;
            let end = (start + 65_535).min(total_len - 1);
            let resp = http
                .get(&stream.url)
                .header(reqwest::header::USER_AGENT, &stream.user_agent)
                .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
                .send()
                .await
                .expect("mid/tail range request");
            assert_eq!(
                resp.status().as_u16(),
                206,
                "{video_id} range {start}-{end} must return 206"
            );
            let bytes = resp.bytes().await.expect("range bytes");
            assert_eq!(bytes.len() as u64, end - start + 1);
        }
        println!("[live-auth] {video_id}: verified MP4 ftyp + HTTP 206 at 0%, 50%, 95%");
    }
}
