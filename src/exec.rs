use crate::atspi::AtspiClient;
use crate::keys::to_xdotool_chords;
use crate::model::{ExecAction, ShortcutItem, WindowContext};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn build_xdotool_args(wid: u64, chords: &[String]) -> Vec<Vec<String>> {
    let mut out = vec![vec![
        "windowactivate".to_string(),
        wid.to_string(),
    ]];
    for chord in chords {
        out.push(vec![
            "key".to_string(),
            "--clearmodifiers".to_string(),
            chord.clone(),
        ]);
    }
    out
}

fn run_cmd_timeout(program: &str, args: &[String], limit: Duration) -> Result<(), String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn {program}: {e}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                return Err(format!("{program} {:?} exited with {status}", args));
            }
            Ok(None) => {
                if start.elapsed() > limit {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{program} timed out after {}ms", limit.as_millis()));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

pub fn run_xdotool(wid: u64, key: &str) -> Result<(), String> {
    let chords = to_xdotool_chords(key);
    if chords.is_empty() {
        return Err("empty shortcut chords".into());
    }
    // Give the window manager a moment to settle after the overlay is hidden.
    std::thread::sleep(Duration::from_millis(30));

    let wid_s = wid.to_string();
    let _ = run_cmd_timeout(
        "xdotool",
        &["windowactivate".to_string(), wid_s.clone()],
        Duration::from_millis(1500),
    );
    let _ = run_cmd_timeout(
        "xdotool",
        &["windowfocus".to_string(), wid_s.clone()],
        Duration::from_millis(1500),
    );
    std::thread::sleep(Duration::from_millis(40));

    for chord in &chords {
        let args = vec!["key".to_string(), "--clearmodifiers".to_string(), chord.clone()];
        run_cmd_timeout("xdotool", &args, Duration::from_millis(1500))?;
        std::thread::sleep(Duration::from_millis(40));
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
        let chords = vec!["ctrl+n".to_string()];
        let args = build_xdotool_args(12345, &chords);
        assert_eq!(args[0], vec!["windowactivate", "12345"]);
        assert_eq!(args[1], vec!["key", "--clearmodifiers", "ctrl+n"]);
    }
}
