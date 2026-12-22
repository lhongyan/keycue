use crate::atspi::AtspiClient;
use crate::keys::to_xdotool_chords;
use crate::model::{ExecAction, ShortcutItem, WindowContext};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn build_activate_args(wid: u64) -> Vec<String> {
    vec![
        "windowactivate".to_string(),
        wid.to_string(),
        "windowfocus".to_string(),
        wid.to_string(),
    ]
}

pub fn build_key_chain_args(chords: &[String]) -> Vec<String> {
    let mut args = Vec::new();
    for (i, chord) in chords.iter().enumerate() {
        if i > 0 {
            args.push("sleep".to_string());
            args.push("0.05".to_string());
        }
        args.push("key".to_string());
        args.push("--clearmodifiers".to_string());
        args.push(chord.clone());
    }
    args
}

fn run_cmd_timeout(program: &str, args: &[String], limit: Duration) -> Result<(), String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn {program}: {e}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut stderr = String::new();
                if let Some(mut se) = child.stderr.take() {
                    let _ = se.read_to_string(&mut stderr);
                }
                let detail = stderr.trim();
                if !status.success() {
                    return Err(if detail.is_empty() {
                        format!("{program} 退出码异常 ({status})")
                    } else {
                        format!("{detail}")
                    });
                }
                // xdotool exits 0 even when it ignores an unknown keysym; surface that as failure.
                if program == "xdotool" && detail.contains("No such key name") {
                    let line = detail.lines().next().unwrap_or(detail);
                    return Err(line.replace("(symbol) ", ""));
                }
                return Ok(());
            }
            Ok(None) => {
                if start.elapsed() > limit {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{program} 超时 ({}ms)", limit.as_millis()));
                }
                std::thread::sleep(Duration::from_millis(15));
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
    if run_cmd_timeout("xdotool", &build_activate_args(wid), Duration::from_millis(1500)).is_err() {
        // Fallback for non-WM environments (e.g. bare Xvfb) where windowactivate fails.
        let _ = run_cmd_timeout(
            "xdotool",
            &["windowfocus".to_string(), wid_s],
            Duration::from_millis(1000),
        );
    }
    std::thread::sleep(Duration::from_millis(30));

    let key_args = build_key_chain_args(&chords);
    run_cmd_timeout("xdotool", &key_args, Duration::from_secs(4))?;
    Ok(())
}

pub async fn execute_item(atspi: Option<&AtspiClient>, item: &ShortcutItem, ctx: &WindowContext) -> Result<(), String> {
    if let ExecAction::MenuAction {
        bus,
        path,
        action_index,
        fallback_key,
    } = &item.action
    {
        if let Some(client) = atspi {
            if let Ok(true) = client.do_action(bus, path, *action_index).await {
                return Ok(());
            }
        }
        if fallback_key.trim().is_empty() {
            return Err("菜单动作调用失败，且没有可用的备用快捷键".to_string());
        }
        let k = fallback_key.clone();
        let wid = ctx.window_id;
        return tokio::task::spawn_blocking(move || run_xdotool(wid, &k))
            .await
            .unwrap_or_else(|e| Err(format!("模拟按键线程异常: {e}")));
    }

    if let ExecAction::Key(key) = &item.action {
        if key.trim().is_empty() {
            return Err("快捷键为空，无法执行".to_string());
        }
        let k = key.clone();
        let wid = ctx.window_id;
        return tokio::task::spawn_blocking(move || run_xdotool(wid, &k))
            .await
            .unwrap_or_else(|e| Err(format!("模拟按键线程异常: {e}")));
    }

    Err("该条目不包含可执行的动作".to_string())
}

#[cfg(test)]
mod tests {
    use super::{build_activate_args, build_key_chain_args};

    #[test]
    fn builds_single_process_activate_and_key_chain() {
        assert_eq!(build_activate_args(12345), vec!["windowactivate", "12345", "windowfocus", "12345"]);
        let chords = vec!["ctrl+k".to_string(), "ctrl+s".to_string()];
        let args = build_key_chain_args(&chords);
        assert_eq!(
            args,
            vec!["key", "--clearmodifiers", "ctrl+k", "sleep", "0.05", "key", "--clearmodifiers", "ctrl+s"]
        );
    }
}
