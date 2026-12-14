use std::fs;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::paths;

const MS_OAUTH: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0";
const MS_SCOPE: &str = "XboxLive.signin offline_access";
const XBL_AUTH: &str = "https://user.auth.xboxlive.com/user/authenticate";
const XSTS_AUTH: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
const MC_LOGIN: &str = "https://api.minecraftservices.com/authentication/login_with_xbox";
const MC_PROFILE: &str = "https://api.minecraftservices.com/minecraft/profile";
/// Azure app registration allowed to call the Minecraft services API.
pub const CLIENT_ID_ENV: &str = "MCCODE_MSA_CLIENT_ID";

/// A Minecraft session for an online-mode server.
#[derive(Debug, Clone)]
pub struct Session {
    pub name: String,
    pub uuid: String,
    pub access_token: String,
}

/// What survives between launches; the access token is minted fresh from it each time.
#[derive(Serialize, Deserialize)]
struct Stored {
    client_id: String,
    refresh_token: String,
}

fn stored_path() -> PathBuf {
    paths::cache_dir().join("account.json")
}

/// Interactive Microsoft device-code sign-in; stores the refresh token and returns the profile name.
pub fn login() -> anyhow::Result<String> {
    let client_id = std::env::var(CLIENT_ID_ENV)
        .map_err(|_| anyhow!("set {CLIENT_ID_ENV} to an Azure app client id approved for the Minecraft services API"))?;
    let code = json_of(
        ureq::post(format!("{MS_OAUTH}/devicecode")).send_form([("client_id", client_id.as_str()), ("scope", MS_SCOPE)]),
        "Microsoft device code request",
    )?;
    let device_code = str_field(&code, "device_code")?;
    eprintln!("{}", str_field(&code, "message")?);
    let interval = Duration::from_secs(code["interval"].as_u64().unwrap_or(5));
    let deadline = Instant::now() + Duration::from_secs(code["expires_in"].as_u64().unwrap_or(900));
    let tokens = loop {
        if Instant::now() > deadline {
            bail!("the Microsoft sign-in code expired; run `mccode login` again");
        }
        sleep(interval);
        let reply = json_of(
            ureq::post(format!("{MS_OAUTH}/token"))
                .config()
                .http_status_as_error(false)
                .build()
                .send_form([
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ("client_id", client_id.as_str()),
                    ("device_code", device_code.as_str()),
                ]),
            "Microsoft token poll",
        )?;
        match reply["error"].as_str() {
            None => break reply,
            Some("authorization_pending" | "slow_down") => continue,
            Some(other) => bail!("Microsoft sign-in failed: {other}"),
        }
    };
    let stored = Stored { client_id, refresh_token: str_field(&tokens, "refresh_token")? };
    let session = minecraft_session(&str_field(&tokens, "access_token")?)?;
    save(&stored)?;
    Ok(session.name)
}

/// Fresh session from the stored refresh token; Microsoft rotates it, so the new one is saved.
pub fn session() -> anyhow::Result<Session> {
    let path = stored_path();
    let text = fs::read_to_string(&path).with_context(|| format!("no Microsoft account at {}; run `mccode login` first", path.display()))?;
    let mut stored: Stored = serde_json::from_str(&text).with_context(|| format!("{} is not a valid account file; run `mccode login`", path.display()))?;
    let tokens = json_of(
        ureq::post(format!("{MS_OAUTH}/token")).send_form([
            ("grant_type", "refresh_token"),
            ("client_id", stored.client_id.as_str()),
            ("refresh_token", stored.refresh_token.as_str()),
            ("scope", MS_SCOPE),
        ]),
        "Microsoft token refresh (run `mccode login` if the account was signed out)",
    )?;
    if let Some(rotated) = tokens["refresh_token"].as_str() {
        stored.refresh_token = rotated.to_owned();
        save(&stored)?;
    }
    minecraft_session(&str_field(&tokens, "access_token")?)
}

fn minecraft_session(ms_token: &str) -> anyhow::Result<Session> {
    let xbl = post_json(
        XBL_AUTH,
        json!({"Properties": {"AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": format!("d={ms_token}")},
               "RelyingParty": "http://auth.xboxlive.com", "TokenType": "JWT"}),
        "Xbox Live sign-in",
    )?;
    let xsts = post_json(
        XSTS_AUTH,
        json!({"Properties": {"SandboxId": "RETAIL", "UserTokens": [str_field(&xbl, "Token")?]},
               "RelyingParty": "rp://api.minecraftservices.com/", "TokenType": "JWT"}),
        "Xbox XSTS authorization",
    )?;
    let uhs = xsts["DisplayClaims"]["xui"][0]["uhs"].as_str().context("Xbox XSTS reply has no user hash")?;
    let mc = post_json(MC_LOGIN, json!({"identityToken": format!("XBL3.0 x={uhs};{}", str_field(&xsts, "Token")?)}), "Minecraft login")?;
    let access_token = str_field(&mc, "access_token")?;
    let profile = json_of(
        ureq::get(MC_PROFILE).header("Authorization", format!("Bearer {access_token}")).call(),
        "Minecraft profile (does the account own Java Edition?)",
    )?;
    Ok(Session { name: str_field(&profile, "name")?, uuid: str_field(&profile, "id")?, access_token })
}

fn save(stored: &Stored) -> anyhow::Result<()> {
    let path = stored_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("failed to create {}", parent.display()))?;
    }
    fs::write(&path, serde_json::to_vec(stored)?).with_context(|| format!("failed to write {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).with_context(|| format!("failed to restrict {}", path.display()))?;
    }
    Ok(())
}

fn post_json(url: &str, body: Value, what: &str) -> anyhow::Result<Value> {
    json_of(
        ureq::post(url).header("Content-Type", "application/json").header("Accept", "application/json").send(body.to_string()),
        what,
    )
}

fn json_of(reply: Result<ureq::http::Response<ureq::Body>, ureq::Error>, what: &str) -> anyhow::Result<Value> {
    let mut response = reply.with_context(|| format!("{what} failed"))?;
    let text = response.body_mut().read_to_string().with_context(|| format!("{what}: unreadable reply"))?;
    serde_json::from_str(&text).with_context(|| format!("{what}: reply is not JSON"))
}

fn str_field(value: &Value, key: &str) -> anyhow::Result<String> {
    value[key].as_str().map(str::to_owned).with_context(|| format!("reply has no `{key}`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn str_field_reads_strings_and_rejects_the_rest() {
        let value = json!({"a": "x", "b": 1});
        assert_eq!(str_field(&value, "a").unwrap(), "x");
        assert!(str_field(&value, "b").is_err());
        assert!(str_field(&value, "c").is_err());
    }
}
