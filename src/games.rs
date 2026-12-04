use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone)]
pub struct Game {
    pub appid: u64,
    pub name: String,
    name_lower: String,
    appid_str: String,
}

struct GameIndex {
    games: Vec<Game>,
    by_appid: HashMap<u64, usize>,
}

const GAMES_JSON: &str = include_str!("../assets/games.json");

static INDEX: OnceLock<GameIndex> = OnceLock::new();

fn index() -> &'static GameIndex {
    INDEX.get_or_init(|| {
        let raw = serde_json::from_str::<Vec<(u64, String)>>(GAMES_JSON).unwrap_or_default();
        let mut games: Vec<Game> = raw
            .into_iter()
            .map(|(appid, name)| {
                let name_lower = name.to_lowercase();
                let appid_str = appid.to_string();
                Game {
                    appid,
                    name,
                    name_lower,
                    appid_str,
                }
            })
            .collect();
        games.sort_by(|a, b| a.name_lower.cmp(&b.name_lower));
        let by_appid = games
            .iter()
            .enumerate()
            .map(|(idx, game)| (game.appid, idx))
            .collect();
        GameIndex { games, by_appid }
    })
}

pub fn all() -> &'static [Game] {
    &index().games
}

pub fn name_for(appid: u64) -> Option<&'static str> {
    let idx = index();
    idx.by_appid
        .get(&appid)
        .map(|&pos| idx.games[pos].name.as_str())
}

pub fn search(query: &str, limit: usize) -> Vec<&'static Game> {
    let needle = query.trim().to_lowercase();
    all()
        .iter()
        .filter(|game| {
            needle.is_empty()
                || game.name_lower.contains(&needle)
                || game.appid_str.contains(&needle)
        })
        .take(limit)
        .collect()
}

fn format_appid(appid: u64) -> (Option<u64>, String) {
    if let Some(name) = name_for(appid) {
        (Some(appid), format!("{name} (App {appid})"))
    } else {
        (
            Some(appid),
            format!("App {appid} (unlisted game, may not support Workshop)"),
        )
    }
}

/// Resolve free-form text from the game field. Returns an app ID and a label.
pub fn resolve_input(text: &str) -> (Option<u64>, String) {
    let text = text.trim();
    if text.is_empty() {
        return (None, String::new());
    }

    if let Some(start) = text.rfind('(') {
        if text.ends_with(')') {
            let inside = &text[start + 1..text.len() - 1];
            if let Ok(appid) = inside.parse::<u64>() {
                if appid > 0 {
                    return format_appid(appid);
                }
            }
        }
    }

    if let Some(appid) = text.parse::<u64>().ok().filter(|value| *value > 0) {
        return format_appid(appid);
    }

    if let Some(appid) = crate::workshop_api::extract_app_id(text).filter(|value| *value > 0) {
        return format_appid(appid);
    }

    let query = text.to_lowercase();
    let exact: Vec<&Game> = all()
        .iter()
        .filter(|game| game.name_lower == query)
        .collect();
    if exact.len() == 1 {
        let game = exact[0];
        return (
            Some(game.appid),
            format!("{} (App {})", game.name, game.appid),
        );
    }

    let matches: Vec<&Game> = all()
        .iter()
        .filter(|game| game.name_lower.contains(&query) || query.contains(&game.name_lower))
        .collect();
    if matches.len() == 1 {
        let game = matches[0];
        return (
            Some(game.appid),
            format!("{} (App {})", game.name, game.appid),
        );
    }
    if matches.len() > 1 {
        let names = matches
            .iter()
            .take(4)
            .map(|game| game.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let suffix = if matches.len() > 4 {
            format!(" (+{} more)", matches.len() - 4)
        } else {
            String::new()
        };
        return (None, format!("Multiple matches: {names}{suffix}"));
    }

    (
        None,
        format!("No game found for '{text}'. Paste a Workshop URL or App ID."),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_known_and_unknown_games() {
        assert_eq!(name_for(4000), Some("Garry's Mod"));
        let (appid, label) = resolve_input("Garry's Mod (4000)");
        assert_eq!(appid, Some(4000));
        assert!(label.contains("Garry's Mod"), "{label}");
        assert!(!label.contains('—'), "{label}");

        let (unknown_id, unknown_label) = resolve_input("99999999");
        assert_eq!(unknown_id, Some(99999999));
        assert!(!unknown_label.contains('—'), "{unknown_label}");
    }
}
