//! Finds game icons on Steam by name, using the system's curl. Only the game's name is sent.

use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use url::Url;

use crate::media::quiet_command;

const SEARCH: &str = "https://steamcommunity.com/actions/SearchApps/";
const IMAGE_DOMAINS: [&str; 2] = [".steamstatic.com", ".steampowered.com"];
const MAX_REPLY: usize = 1024 * 1024;

/// Downloads a web address. Tests supply their own.
pub(crate) type Fetch<'a> = &'a dyn Fn(&Url) -> Result<Vec<u8>>;

#[derive(Deserialize)]
struct App {
    name: String,
    #[serde(default)]
    icon: String,
}

/// The icon address of the Steam game with this name, ignoring case and punctuation.
pub(crate) fn find_icon(game: &str, fetch: Fetch) -> Result<Option<Url>> {
    let wanted = match_key(game);
    if wanted.is_empty() {
        return Ok(None);
    }
    let mut search = Url::parse(SEARCH).expect("valid search address");
    search.path_segments_mut().expect("web address").pop_if_empty().push(game);
    let apps: Vec<App> = serde_json::from_slice(&fetch(&search)?).context("Steam sent an unexpected reply")?;
    Ok(apps.iter().filter(|app| match_key(&app.name) == wanted).find_map(|app| image_address(&app.icon)))
}

/// Compares names without case, spacing or punctuation, so "Rainbow Six® Siege" matches "rainbow six siege".
fn match_key(name: &str) -> String {
    name.replace('&', " and ").chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn image_address(address: &str) -> Option<Url> {
    let url = Url::parse(address).ok()?;
    let from_steam = url.scheme() == "https"
        && url.host_str().is_some_and(|host| IMAGE_DOMAINS.iter().any(|domain| host.ends_with(domain)));
    from_steam.then_some(url)
}

/// Fetches an HTTPS address with curl, which Windows and most Linux systems include.
pub(crate) fn download(url: &Url) -> Result<Vec<u8>> {
    let output = quiet_command("curl")
        .args(["--silent", "--fail", "--location", "--proto", "=https", "--proto-redir", "=https",
               "--max-redirs", "3", "--connect-timeout", "5", "--max-time", "15",
               "--max-filesize", "1048576", "--user-agent", "Wisp", "--url", url.as_str()])
        .output()
        .context("Wisp uses curl to look up icons on Steam. Install curl, or choose images yourself")?;
    ensure!(output.status.success(), "Wisp couldn't reach Steam. Check your internet connection and try again");
    ensure!(output.stdout.len() <= MAX_REPLY, "Steam sent more than Wisp expected");
    Ok(output.stdout)
}
