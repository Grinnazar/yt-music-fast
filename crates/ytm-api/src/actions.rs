use serde_json::{json, Map, Value};
use ytm_core::{AccountInfo, LikeStatus, SessionData, YtmError};

use crate::browse::{best_thumbnail, extract_text};
use crate::client::InnerClient;

/// Verifies a session via `account/account_menu` and extracts [`AccountInfo`].
pub async fn verify_account_menu(
    client: &InnerClient,
    session: &SessionData,
) -> Result<AccountInfo, YtmError> {
    let mut body = Map::new();
    body.insert("deviceTheme".into(), json!("DEVICE_THEME_SUPPORTED"));
    body.insert(
        "userInterfaceTheme".into(),
        json!("USER_INTERFACE_THEME_DARK"),
    );

    let val = client
        .web_remix_post_with_session("account/account_menu", body, session)
        .await?;

    parse_account_menu_response(&val)
}

/// Parses an `account/account_menu` JSON payload into [`AccountInfo`].
/// Missing `activeAccountHeaderRenderer` indicates an expired or invalid session.
pub fn parse_account_menu_response(val: &Value) -> Result<AccountInfo, YtmError> {
    let header = val
        .get("actions")
        .and_then(Value::as_array)
        .and_then(|actions| {
            actions.iter().find_map(|a| {
                a.pointer(
                    "/openPopupAction/popup/multiPageMenuRenderer/header/activeAccountHeaderRenderer",
                )
            })
        })
        .ok_or_else(|| {
            YtmError::AuthRequired(
                "session expired or unauthenticated (account header missing)".into(),
            )
        })?;

    let name = header
        .get("accountName")
        .and_then(extract_text)
        .ok_or_else(|| {
            YtmError::AuthRequired("account menu response missing accountName".into())
        })?;

    let handle = header
        .get("channelHandle")
        .and_then(extract_text)
        .or_else(|| header.get("email").and_then(extract_text));

    let avatar_url = header.get("accountPhoto").and_then(best_thumbnail);

    Ok(AccountInfo {
        name,
        handle,
        avatar_url,
    })
}

/// Rates a YouTube Music track (`like/like`, `like/dislike`, `like/removelike`).
pub async fn rate_track(
    client: &InnerClient,
    video_id: &str,
    status: LikeStatus,
) -> Result<(), YtmError> {
    if client.session.read().await.is_none() {
        return Err(YtmError::AuthRequired(
            "sign in to rate tracks".into(),
        ));
    }

    let endpoint = match status {
        LikeStatus::Liked => "like/like",
        LikeStatus::Disliked => "like/dislike",
        LikeStatus::Indifferent => "like/removelike",
    };

    let mut body = Map::new();
    body.insert("target".into(), json!({ "videoId": video_id }));

    let _ = client.web_remix_post(endpoint, body, true).await?;
    Ok(())
}
