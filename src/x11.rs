use crate::model::WindowContext;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageData, ClientMessageEvent, ConfigureWindowAux, ConnectionExt,
    GrabMode, InputFocus, ModMask, PropMode, StackMode, Window, CLIENT_MESSAGE_EVENT, EventMask,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as WrapperConnectionExt;

pub const SHIFT: u16 = 1 << 0;
pub const CONTROL: u16 = 1 << 2;
pub const MOD1: u16 = 1 << 3;
pub const MOD4: u16 = 1 << 6;

pub fn open_x11() -> Result<(RustConnection, usize), String> {
    x11rb::connect(None).map_err(|e| format!("cannot connect to X server: {e}"))
}

pub fn root_window(conn: &RustConnection, screen_num: usize) -> u32 {
    conn.setup().roots[screen_num].root
}

pub fn intern_atom(conn: &RustConnection, name: &str) -> Result<Atom, String> {
    conn.intern_atom(false, name.as_bytes())
        .map_err(|e| e.to_string())?
        .reply()
        .map(|r| r.atom)
        .map_err(|e| e.to_string())
}

pub fn get_active_window(conn: &RustConnection, root: Window) -> Option<Window> {
    let atom = intern_atom(conn, "_NET_ACTIVE_WINDOW").ok()?;
    let reply = conn
        .get_property(false, root, atom, AtomEnum::ANY, 0, 16)
        .ok()?
        .reply()
        .ok()?;
    if reply.format == 32 && reply.value.len() >= 4 {
        let wid = u32::from_ne_bytes([reply.value[0], reply.value[1], reply.value[2], reply.value[3]]);
        if wid != 0 {
            return Some(wid);
        }
    }
    conn.get_input_focus()
        .ok()?
        .reply()
        .ok()
        .map(|r| r.focus)
        .filter(|w| *w != 0)
}

pub fn read_prop_u32(conn: &RustConnection, wid: Window, name: &str) -> Option<u32> {
    let atom = intern_atom(conn, name).ok()?;
    let reply = conn
        .get_property(false, wid, atom, AtomEnum::ANY, 0, 16)
        .ok()?
        .reply()
        .ok()?;
    if reply.format == 32 && reply.value.len() >= 4 {
        Some(u32::from_ne_bytes([
            reply.value[0],
            reply.value[1],
            reply.value[2],
            reply.value[3],
        ]))
    } else {
        None
    }
}

pub fn read_prop_bytes(conn: &RustConnection, wid: Window, name: &str) -> Option<Vec<u8>> {
    let atom = intern_atom(conn, name).ok()?;
    conn.get_property(false, wid, atom, AtomEnum::ANY, 0, 4096)
        .ok()?
        .reply()
        .ok()
        .map(|r| r.value)
}

pub fn get_window_context(
    conn: &RustConnection,
    _root: Window,
    wid: Window,
) -> Option<WindowContext> {
    if wid == 0 {
        return None;
    }
    let pid = read_prop_u32(conn, wid, "_NET_WM_PID").unwrap_or(0);
    let mut wm_instance = String::new();
    let mut wm_class = String::new();
    if let Some(raw) = read_prop_bytes(conn, wid, "WM_CLASS") {
        let mut parts = raw.split(|b| *b == 0);
        if let Some(inst) = parts.next() {
            wm_instance = String::from_utf8_lossy(inst).to_string();
        }
        if let Some(cls) = parts.next() {
            wm_class = String::from_utf8_lossy(cls).to_string();
        }
    }
    let title = intern_atom(conn, "_NET_WM_NAME")
        .ok()
        .and_then(|atom| {
            conn.get_property(false, wid, atom, AtomEnum::ANY, 0, 1024)
                .ok()?
                .reply()
                .ok()
                .map(|r| String::from_utf8_lossy(&r.value).to_string())
        })
        .or_else(|| {
            read_prop_bytes(conn, wid, "WM_NAME")
                .map(|v| String::from_utf8_lossy(&v).to_string())
        })
        .unwrap_or_default();

    Some(WindowContext {
        window_id: wid as u64,
        pid,
        wm_instance,
        wm_class,
        title,
    })
}

pub fn get_client_list(conn: &RustConnection, root: Window) -> Vec<Window> {
    let Some(atom) = intern_atom(conn, "_NET_CLIENT_LIST").ok() else {
        return Vec::new();
    };
    let Ok(cookie) = conn.get_property(false, root, atom, AtomEnum::ANY, 0, 16384) else {
        return Vec::new();
    };
    let Ok(reply) = cookie.reply() else {
        return Vec::new();
    };
    if reply.format != 32 {
        return Vec::new();
    }
    reply
        .value
        .chunks_exact(4)
        .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

pub fn window_is_mapped(conn: &RustConnection, wid: Window) -> bool {
    conn.get_window_attributes(wid)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.map_state == x11rb::protocol::xproto::MapState::VIEWABLE)
        .unwrap_or(false)
}

pub fn parse_hotkey_spec(spec: &str) -> Result<(u32, u16), String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("empty hotkey".into());
    }
    let mut mods: u16 = 0;
    let mut key_part: Option<&str> = None;
    let parts: Vec<&str> = spec.split('+').map(|s| s.trim()).collect();
    for (i, part) in parts.iter().enumerate() {
        let lower = part.to_ascii_lowercase();
        let mod_bit = match lower.as_str() {
            "shift" => Some(SHIFT),
            "ctrl" | "control" => Some(CONTROL),
            "alt" | "mod1" => Some(MOD1),
            "super" | "win" | "meta" | "mod4" => Some(MOD4),
            _ => None,
        };
        match mod_bit {
            Some(bit) if i + 1 < parts.len() || parts.len() == 1 => {
                if part.is_empty() {
                    return Err(format!("invalid modifier in {spec}"));
                }
                mods |= bit;
            }
            _ => {
                if i != parts.len() - 1 {
                    return Err(format!("unexpected token '{part}' in {spec}"));
                }
                key_part = Some(part);
            }
        }
    }
    let key = key_part.ok_or_else(|| format!("missing key in {spec}"))?;
    let lower = key.to_ascii_lowercase();
    let keysym: u32 = match lower.as_str() {
        "space" => 0x20,
        "return" | "enter" => 0xFF0D,
        "esc" | "escape" => 0xFF1B,
        "tab" => 0xFF09,
        "backspace" => 0xFF08,
        "delete" | "del" => 0xFFFF,
        "insert" | "ins" => 0xFF63,
        "home" => 0xFF50,
        "end" => 0xFF57,
        "pgup" | "pageup" => 0xFF55,
        "pgdown" | "pagedown" => 0xFF56,
        "up" => 0xFF52,
        "down" => 0xFF54,
        "left" => 0xFF51,
        "right" => 0xFF53,
        _ => {
            if let Some(num) = lower.strip_prefix('f') {
                if let Ok(n) = num.parse::<u32>() {
                    if (1..=24).contains(&n) {
                        0xFFBE + (n - 1)
                    } else {
                        return Err(format!("F-key out of range in {spec}"));
                    }
                } else if key.chars().count() == 1 {
                    key.chars().next().unwrap() as u32
                } else {
                    return Err(format!("unknown key '{key}' in {spec}"));
                }
            } else if key.chars().count() == 1 {
                key.chars().next().unwrap() as u32
            } else {
                return Err(format!("unknown key '{key}' in {spec}"));
            }
        }
    };
    Ok((keysym, mods))
}

pub fn keysym_to_keycode(conn: &RustConnection, keysym: u32) -> Option<u8> {
    let setup = conn.setup();
    let min_kc = setup.min_keycode;
    let max_kc = setup.max_keycode;
    let count = max_kc.saturating_sub(min_kc).saturating_add(1);
    if count == 0 {
        return None;
    }
    let reply = conn.get_keyboard_mapping(min_kc, count).ok()?.reply().ok()?;
    let per = reply.keysyms_per_keycode as usize;
    if per == 0 {
        return None;
    }
    for (idx, chunk) in reply.keysyms.chunks_exact(per).enumerate() {
        if chunk.contains(&keysym) {
            let kc = min_kc as usize + idx;
            if kc <= u8::MAX as usize {
                return Some(kc as u8);
            }
        }
    }
    None
}

pub fn grab_key_with_locks(
    conn: &RustConnection,
    root: Window,
    keycode: u8,
    mods: u16,
) -> Result<(), String> {
    const NUMLOCK_MASK: u16 = 1 << 4; // Mod2
    let lock = u16::from(ModMask::LOCK);
    let extra_masks = [
        0u16,
        lock,
        NUMLOCK_MASK,
        lock | NUMLOCK_MASK,
    ];
    let mut cookies = Vec::new();
    for extra in extra_masks {
        let cookie = conn
            .grab_key(
                false,
                root,
                ModMask::from(mods | extra),
                keycode,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )
            .map_err(|e| e.to_string())?;
        cookies.push(cookie);
    }
    conn.flush().map_err(|e| e.to_string())?;
    for cookie in cookies {
        if let Err(e) = cookie.check() {
            return Err(format!(
                "XGrabKey failed (hotkey probably already grabbed by another X11 client): {e}"
            ));
        }
    }
    Ok(())
}

pub fn key_event_matches(ev_mods: u16, mods: u16) -> bool {
    let lock = u16::from(ModMask::LOCK);
    const NUMLOCK_MASK: u16 = 1 << 4;
    (ev_mods & !(lock | NUMLOCK_MASK)) == mods
}

pub fn raise_and_focus(conn: &RustConnection, root: Window, wid: Window, timestamp: u32) -> Result<(), String> {
    let above = intern_atom(conn, "_NET_WM_STATE_ABOVE")?;
    let _ = above;
    let wm_state = intern_atom(conn, "_NET_WM_STATE")?;
    let _ = wm_state;
    conn.configure_window(wid, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))
        .map_err(|e| e.to_string())?;
    conn.map_window(wid).map_err(|e| e.to_string())?;

    let user_time = intern_atom(conn, "_NET_WM_USER_TIME")?;
    conn.change_property32(PropMode::REPLACE, wid, user_time, AtomEnum::CARDINAL, &[timestamp])
        .map_err(|e| e.to_string())?;

    let active_atom = intern_atom(conn, "_NET_ACTIVE_WINDOW")?;
    let data = ClientMessageData::from([1u32, timestamp, 0, 0, 0]);
    let event = ClientMessageEvent {
        response_type: CLIENT_MESSAGE_EVENT,
        format: 32,
        sequence: 0,
        window: wid,
        type_: active_atom,
        data,
    };
    conn.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )
    .map_err(|e| e.to_string())?;

    let _ = conn.set_input_focus(InputFocus::PARENT, wid, timestamp);
    conn.flush().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn poll_hotkey_event(conn: &RustConnection, keycode: u8, mods: u16) -> Result<Option<u32>, String> {
    match conn.wait_for_event() {
        Ok(Event::KeyPress(ev)) => {
            if ev.detail == keycode && key_event_matches(u16::from(ev.state), mods) {
                Ok(Some(ev.time))
            } else {
                Ok(None)
            }
        }
        Ok(_) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::{key_event_matches, parse_hotkey_spec, CONTROL, MOD1, MOD4, SHIFT};

    #[test]
    fn parses_modifier_combinations() {
        let (ks, mods) = parse_hotkey_spec("Alt+Shift+Space").unwrap();
        assert_eq!(mods, MOD1 | SHIFT);
        assert_eq!(ks, 0x20);

        let (ks, mods) = parse_hotkey_spec("Ctrl+/").unwrap();
        assert_eq!(mods, CONTROL);
        assert_eq!(ks, '/' as u32);

        let (ks, mods) = parse_hotkey_spec("Super+F1").unwrap();
        assert_eq!(mods, MOD4);
        assert_eq!(ks, 0xFFBE);

        assert!(parse_hotkey_spec("").is_err());
        assert!(parse_hotkey_spec("Alt+UnknownKey").is_err());
    }

    #[test]
    fn lock_and_numlock_bits_ignored() {
        assert!(key_event_matches(MOD1 | (1 << 1) | (1 << 4), MOD1));
        assert!(!key_event_matches(MOD1 | SHIFT, MOD1));
    }
}
