use crate::atspi::AtspiClient;
use crate::keys::to_xdotool_chords;
use crate::model::{ExecAction, ShortcutItem, WindowContext};
use std::process::Command;
use std::time::Duration;

pub fn build_xdotool_args(wid: u64, chords: &[Vec<String>]) -> Vec<Vec<String>> {
    let mut out = vec![vec![
        "windowactivate".to_string(),
        "--sync".to_string(),
        wid.to_string(),
    ]];
    for chord in chords {
        let mut args = vec!["key".to_string(), "--clearmodifiers".to_string()];
        args.extend(chord.iter().cloned());
        out.push(args);
    }
    out
}

pub fn run_xdotool(wid: u64, key: &str) -> Result<(), String> {
    let chords = to_xdotool_chords(key);
    if chords.is_empty() {
        return Err("empty shortcut chords".into());
    }
    let args_list = build_xdotool_args(wid, &chords);
    for (idx, args) in args_list.iter().enumerate() {
        let status = Command::new("xdotool")
            .args(args)
            .status()
            .map_err(|e| format!("failed to spawn xdotool: {e}"))?;
        if !status.success() {
            return Err(format!("xdotool {:?} exited with {status}", args));
        }
        if idx == 0 && args_list.len() > 1 {
            std::thread::sleep(Duration::from_millis(40));
        } else if idx > 0 {
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    Ok(())
}

pub async fn execute_item(atspi: Option<&AtspiClient>, item: &ShortcutItem, ctx: &WindowContext) {
    if let ExecAction::MenuAction {
        bus,
        path,
        action_index,
        fallback_key,
    } = &item.action
    {
        if let Some(client) = atspi {
            if let Ok(true) = client.do_action(bus, path, *action_index).await {
                return;
            }
        }
        if !fallback_key.trim().is_empty() {
            let k = fallback_key.clone();
            let wid = ctx.window_id;
            let _ = tokio::task::spawn_blocking(move || run_xdotool(wid, &k)).await;
        }
        return;
    }

    if let ExecAction::Key(key) = &item.action {
        if !key.trim().is_empty() {
            let k = key.clone();
            let wid = ctx.window_id;
            let _ = tokio::task::spawn_blocking(move || run_xdotool(wid, &k)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::build_xdotool_args;

    #[test]
    fn builds_expected_xdotool_sequence() {
        let chords = vec![vec!["ctrl".into(), "n".into()]];
        let args = build_xdotool_args(12345, &chords);
        assert_eq!(args[0], vec!["windowactivate", "--sync", "12345"]);
        assert_eq!(args[1], vec!["key", "--clearmodifiers", "ctrl", "n"]);
    }
}
