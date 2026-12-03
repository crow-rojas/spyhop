// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! X11 window placement through EWMH (spec §8, plan task 10), with x11rb.
//!
//! - Enumerate `_NET_CLIENT_LIST`; match on `_NET_WM_NAME`/`WM_NAME`, `WM_CLASS` and the process
//!   name behind `_NET_WM_PID`.
//! - Change desktop with a `_NET_WM_DESKTOP` client message to the root window, move and resize
//!   with `_NET_MOVERESIZE_WINDOW` (or `ConfigureWindow` when the window manager lacks it), and
//!   maximize with `_NET_WM_STATE`. Every request says it comes from a pager (source 2), the
//!   EWMH way for a tool that is not the application.
//! - Never `_NET_ACTIVE_WINDOW`, never `_NET_CURRENT_DESKTOP`, never the active window. The
//!   active window is read before and after each pass so a focus change shows in the logs.
//!
//! Monitors come from RandR `GetMonitors`, numbered from 1 left to right (then top to bottom),
//! inside `_NET_WORKAREA` of the target desktop.

use std::path::Path;

use treile_core::config::Rect;
use treile_core::windows::{Action, Area, WindowInfo};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{
    self, AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, EventMask, Window,
};
use x11rb::rust_connection::{DefaultStream, RustConnection};

x11rb::atom_manager! {
    pub Atoms: AtomsCookie {
        _NET_SUPPORTED,
        _NET_CLIENT_LIST,
        _NET_ACTIVE_WINDOW,
        _NET_WM_DESKTOP,
        _NET_NUMBER_OF_DESKTOPS,
        _NET_WORKAREA,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_WM_STATE,
        _NET_WM_STATE_HIDDEN,
        _NET_WM_STATE_MAXIMIZED_VERT,
        _NET_WM_STATE_MAXIMIZED_HORZ,
        _NET_MOVERESIZE_WINDOW,
        _NET_FRAME_EXTENTS,
        UTF8_STRING,
    }
}

/// Pager source indication (EWMH "Source indication in requests").
const SOURCE_PAGER: u32 = 2;
/// `_NET_WM_DESKTOP` of a window on every desktop.
const ALL_DESKTOPS: u32 = 0xFFFF_FFFF;
/// Geometry within this many pixels counts as already placed.
const TOLERANCE: i32 = 2;

/// A connection to one X display.
pub struct X11 {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
    moveresize: bool,
}

/// Where to find the display: `DISPLAY` and the cookie file of the desktop session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    pub display: String,
    pub xauthority: Option<String>,
}

impl X11 {
    /// Connects to `display`, authenticating with the `MIT-MAGIC-COOKIE-1` for that display
    /// from `xauthority` when given (the agent runs as root, not as the desktop user).
    pub fn connect(display: &Display) -> Result<X11, String> {
        let (conn, screen) = open(display)?;
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn).map_err(err)?.reply().map_err(err)?;
        let supported = get_atoms(&conn, root, atoms._NET_SUPPORTED)?;
        if !supported.contains(&atoms._NET_CLIENT_LIST)
            || !supported.contains(&atoms._NET_WM_DESKTOP)
        {
            return Err("the window manager does not support EWMH desktops (_NET_CLIENT_LIST, _NET_WM_DESKTOP)".into());
        }
        let moveresize = supported.contains(&atoms._NET_MOVERESIZE_WINDOW);
        Ok(X11 {
            conn,
            root,
            atoms,
            moveresize,
        })
    }

    pub fn active(&self) -> Option<Window> {
        get_u32s(
            &self.conn,
            self.root,
            self.atoms._NET_ACTIVE_WINDOW,
            AtomEnum::WINDOW.into(),
        )
        .ok()
        .and_then(|v| v.first().copied())
        .filter(|w| *w != 0)
    }

    pub fn desktop_count(&self) -> u32 {
        get_u32s(
            &self.conn,
            self.root,
            self.atoms._NET_NUMBER_OF_DESKTOPS,
            AtomEnum::CARDINAL.into(),
        )
        .ok()
        .and_then(|v| v.first().copied())
        .unwrap_or(1)
    }

    /// Every managed top-level window.
    pub fn windows(&self) -> Result<Vec<WindowInfo>, String> {
        let active = self.active();
        let ids = get_u32s(
            &self.conn,
            self.root,
            self.atoms._NET_CLIENT_LIST,
            AtomEnum::WINDOW.into(),
        )?;
        Ok(ids
            .into_iter()
            .filter_map(|w| self.window(w, active).ok())
            .collect())
    }

    fn window(&self, w: Window, active: Option<Window>) -> Result<WindowInfo, String> {
        let a = &self.atoms;
        let title = get_string(&self.conn, w, a._NET_WM_NAME, a.UTF8_STRING)
            .filter(|t| !t.is_empty())
            .or_else(|| {
                get_string(
                    &self.conn,
                    w,
                    AtomEnum::WM_NAME.into(),
                    AtomEnum::STRING.into(),
                )
            })
            .unwrap_or_default();
        let classes = get_string(
            &self.conn,
            w,
            AtomEnum::WM_CLASS.into(),
            AtomEnum::STRING.into(),
        )
        .map(|c| {
            c.split('\0')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
        let pid = get_u32s(&self.conn, w, a._NET_WM_PID, AtomEnum::CARDINAL.into())
            .ok()
            .and_then(|v| v.first().copied());
        let exe = pid
            .and_then(|p| std::fs::read_to_string(format!("/proc/{p}/comm")).ok())
            .map(|s| s.trim().to_owned());
        let desktop = get_u32s(&self.conn, w, a._NET_WM_DESKTOP, AtomEnum::CARDINAL.into())
            .ok()
            .and_then(|v| v.first().copied())
            .filter(|d| *d != ALL_DESKTOPS)
            .map(|d| d + 1);
        let state = get_atoms(&self.conn, w, a._NET_WM_STATE).unwrap_or_default();
        Ok(WindowInfo {
            id: w.to_string(),
            title,
            exe,
            classes,
            aumid: None,
            desktop,
            geometry: self.frame(w).ok(),
            active: active == Some(w),
            minimized: state.contains(&a._NET_WM_STATE_HIDDEN),
        })
    }

    /// The window's outer frame in root coordinates (client geometry plus `_NET_FRAME_EXTENTS`).
    fn frame(&self, w: Window) -> Result<Area, String> {
        let g = self
            .conn
            .get_geometry(w)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let t = self
            .conn
            .translate_coordinates(w, self.root, 0, 0)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let [l, r, top, b] = self.extents(w);
        Ok(Area {
            x: i32::from(t.dst_x) - l as i32,
            y: i32::from(t.dst_y) - top as i32,
            w: u32::from(g.width) + l + r,
            h: u32::from(g.height) + top + b,
        })
    }

    fn extents(&self, w: Window) -> [u32; 4] {
        match get_u32s(
            &self.conn,
            w,
            self.atoms._NET_FRAME_EXTENTS,
            AtomEnum::CARDINAL.into(),
        )
        .as_deref()
        {
            Ok([l, r, t, b, ..]) => [*l, *r, *t, *b],
            _ => [0; 4],
        }
    }

    /// RandR monitors, left to right, then top to bottom.
    pub fn monitors(&self) -> Result<Vec<Area>, String> {
        let reply = self
            .conn
            .randr_get_monitors(self.root, true)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let mut monitors: Vec<Area> = reply
            .monitors
            .iter()
            .map(|m| Area {
                x: m.x.into(),
                y: m.y.into(),
                w: m.width.into(),
                h: m.height.into(),
            })
            .collect();
        monitors.sort_by_key(|m| (m.x, m.y));
        Ok(monitors)
    }

    /// Displays numbered as `monitor = N` counts them (left to right, then top to bottom), with
    /// RandR's names and primary flag, for `treile displays`. X11 has no per-display scale.
    pub fn displays(&self) -> Result<Vec<treile_core::windows::DisplayInfo>, String> {
        let reply = self
            .conn
            .randr_get_monitors(self.root, true)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let mut list: Vec<(Area, bool, String)> = reply
            .monitors
            .iter()
            .map(|m| {
                let name = self
                    .conn
                    .get_atom_name(m.name)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .map(|r| String::from_utf8_lossy(&r.name).into_owned())
                    .unwrap_or_default();
                (
                    Area {
                        x: m.x.into(),
                        y: m.y.into(),
                        w: m.width.into(),
                        h: m.height.into(),
                    },
                    m.primary,
                    name,
                )
            })
            .collect();
        list.sort_by_key(|(a, ..)| (a.x, a.y));
        let workarea = self.workarea(1);
        Ok(list
            .into_iter()
            .enumerate()
            .map(
                |(i, (bounds, primary, name))| treile_core::windows::DisplayInfo {
                    number: i as u32 + 1,
                    name,
                    primary,
                    bounds,
                    work: workarea.and_then(|w| w.intersect(bounds)).unwrap_or(bounds),
                    scale: None,
                },
            )
            .collect())
    }

    /// `_NET_WORKAREA` of a 1-based desktop (the screen minus panels), if the WM sets it.
    fn workarea(&self, desktop: u32) -> Option<Area> {
        let v = get_u32s(
            &self.conn,
            self.root,
            self.atoms._NET_WORKAREA,
            AtomEnum::CARDINAL.into(),
        )
        .ok()?;
        let i = (desktop.saturating_sub(1) as usize) * 4;
        let [x, y, w, h] = v.get(i..i + 4)?.try_into().ok()?;
        Some(Area {
            x: x as i32,
            y: y as i32,
            w,
            h,
        })
    }

    /// Carries out one action. Returns what it changed, for the log.
    pub fn apply(&self, action: &Action, windows: &[WindowInfo]) -> Result<Vec<String>, String> {
        let w: Window = action
            .window
            .parse()
            .map_err(|_| format!("bad window id {}", action.window))?;
        if self.active() == Some(w) {
            return Ok(vec!["skipped: became active".into()]);
        }
        let info = windows.iter().find(|i| i.id == action.window);
        let mut done = Vec::new();
        if let Some(d) = action.desktop {
            let count = self.desktop_count();
            if d > count {
                return Err(format!(
                    "desktop {d} does not exist (the window manager has {count})"
                ));
            }
            self.client_message(
                w,
                self.atoms._NET_WM_DESKTOP,
                [d - 1, SOURCE_PAGER, 0, 0, 0],
            )?;
            done.push(format!("desktop {d}"));
        }
        if let Some((monitor, rect)) = action.place {
            let monitors = self.monitors()?;
            let mon = *monitors
                .get(monitor.saturating_sub(1) as usize)
                .ok_or_else(|| {
                    format!(
                        "monitor {monitor} does not exist ({} found)",
                        monitors.len()
                    )
                })?;
            let desktop = action.desktop.or(info.and_then(|i| i.desktop)).unwrap_or(1);
            let area = self
                .workarea(desktop)
                .and_then(|wa| wa.intersect(mon))
                .unwrap_or(mon);
            let target = area.place(rect);
            let state = get_atoms(&self.conn, w, self.atoms._NET_WM_STATE).unwrap_or_default();
            let maximized = state.contains(&self.atoms._NET_WM_STATE_MAXIMIZED_VERT)
                && state.contains(&self.atoms._NET_WM_STATE_MAXIMIZED_HORZ);
            let frame = self.frame(w).ok();
            if rect == Rect::Maximized {
                let on_monitor = frame
                    .is_some_and(|f| contains(mon, f.x + f.w as i32 / 2, f.y + f.h as i32 / 2));
                if !(maximized && on_monitor) {
                    if maximized {
                        self.set_maximized(w, false)?;
                    }
                    self.move_resize(
                        w,
                        Area {
                            w: target.w / 2,
                            h: target.h / 2,
                            ..target
                        },
                    )?;
                    self.set_maximized(w, true)?;
                    done.push(format!("maximized on monitor {monitor}"));
                }
            } else if maximized || !frame.is_some_and(|f| close(f, target)) {
                if maximized {
                    self.set_maximized(w, false)?;
                }
                self.move_resize(w, target)?;
                done.push(format!("{rect:?} on monitor {monitor}"));
            }
        }
        self.conn.flush().map_err(err)?;
        Ok(done)
    }

    /// Moves and resizes so the outer frame fills `area`.
    fn move_resize(&self, w: Window, area: Area) -> Result<(), String> {
        let [l, r, t, b] = self.extents(w);
        let width = area.w.saturating_sub(l + r).max(1);
        let height = area.h.saturating_sub(t + b).max(1);
        if self.moveresize {
            // Gravity NorthWest (1): x, y place the frame's outer corner. Flags: x, y, w, h.
            let flags = 1 | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 11) | (SOURCE_PAGER << 12);
            self.client_message(
                w,
                self.atoms._NET_MOVERESIZE_WINDOW,
                [flags, area.x as u32, area.y as u32, width, height],
            )
        } else {
            let aux = ConfigureWindowAux::new()
                .x(area.x + l as i32)
                .y(area.y + t as i32)
                .width(width)
                .height(height);
            self.conn.configure_window(w, &aux).map_err(err)?;
            Ok(())
        }
    }

    fn set_maximized(&self, w: Window, on: bool) -> Result<(), String> {
        let a = &self.atoms;
        self.client_message(
            w,
            a._NET_WM_STATE,
            [
                u32::from(on),
                a._NET_WM_STATE_MAXIMIZED_VERT,
                a._NET_WM_STATE_MAXIMIZED_HORZ,
                SOURCE_PAGER,
                0,
            ],
        )
    }

    fn client_message(&self, w: Window, kind: xproto::Atom, data: [u32; 5]) -> Result<(), String> {
        let event = ClientMessageEvent::new(32, w, kind, data);
        self.conn
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                event,
            )
            .map_err(err)?;
        Ok(())
    }
}

/// Opens an X connection to `display` (see [`X11::connect`]); also what tests use as a client.
pub fn open(display: &Display) -> Result<(RustConnection, usize), String> {
    let parsed = x11rb_protocol::parse_display::parse_display(Some(&display.display))
        .map_err(|e| format!("DISPLAY {:?}: {e}", display.display))?;
    let screen = usize::from(parsed.screen);
    let stream = open_stream(&parsed)
        .map_err(|e| format!("cannot reach X display {}: {e}", display.display))?;
    let (name, data) = match &display.xauthority {
        Some(path) => cookie(Path::new(path), parsed.display)?.unwrap_or_default(),
        None => Default::default(),
    };
    let conn = RustConnection::connect_to_stream_with_auth_info(stream, screen, name, data)
        .map_err(|e| format!("X display {}: {e}", display.display))?;
    Ok((conn, screen))
}

fn contains(a: Area, x: i32, y: i32) -> bool {
    x >= a.x && y >= a.y && x < a.x + a.w as i32 && y < a.y + a.h as i32
}

fn close(a: Area, b: Area) -> bool {
    (a.x - b.x).abs() <= TOLERANCE
        && (a.y - b.y).abs() <= TOLERANCE
        && (a.w as i32 - b.w as i32).abs() <= TOLERANCE
        && (a.h as i32 - b.h as i32).abs() <= TOLERANCE
}

fn err(e: impl std::fmt::Display) -> String {
    format!("X11: {e}")
}

/// Opens the display's socket. Linux X servers also listen on the abstract socket
/// `@/tmp/.X11-unix/X<n>`, which libxcb tries and x11rb does not; it is the only one when
/// `/tmp/.X11-unix` is not writable (a private Xvfb under WSLg, a sandboxed session).
fn open_stream(
    parsed: &x11rb_protocol::parse_display::ParsedDisplay,
) -> std::io::Result<DefaultStream> {
    let mut last = None;
    for addr in parsed.connect_instruction() {
        match DefaultStream::connect(&addr) {
            Ok((stream, _)) => return Ok(stream),
            Err(e) => last = Some(e),
        }
    }
    if parsed.host.is_empty() {
        use std::os::linux::net::SocketAddrExt;
        let name = format!("/tmp/.X11-unix/X{}", parsed.display);
        let addr = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes())?;
        if let Ok(stream) = std::os::unix::net::UnixStream::connect_addr(&addr) {
            return DefaultStream::from_unix_stream(stream).map(|(s, _)| s);
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no address to try")))
}

/// An X authorization: (protocol name, data).
pub type Cookie = (Vec<u8>, Vec<u8>);

/// The `MIT-MAGIC-COOKIE-1` for display number `display` in an Xauthority file: entries of
/// family (u16), address, number, name and data, each a big-endian u16 length and bytes.
pub fn cookie(path: &Path, display: u16) -> Result<Option<Cookie>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(parse_xauthority(&bytes, display))
}

pub fn parse_xauthority(mut bytes: &[u8], display: u16) -> Option<Cookie> {
    fn field<'a>(b: &mut &'a [u8]) -> Option<&'a [u8]> {
        let len = usize::from(u16::from_be_bytes([*b.first()?, *b.get(1)?]));
        let value = b.get(2..2 + len)?;
        *b = &b[2 + len..];
        Some(value)
    }
    let want = display.to_string();
    while bytes.len() >= 2 {
        bytes = &bytes[2..]; // family
        let _address = field(&mut bytes)?;
        let number = field(&mut bytes)?;
        let name = field(&mut bytes)?;
        let data = field(&mut bytes)?;
        if name == b"MIT-MAGIC-COOKIE-1" && (number.is_empty() || number == want.as_bytes()) {
            return Some((name.to_vec(), data.to_vec()));
        }
    }
    None
}

fn get_u32s(
    conn: &RustConnection,
    w: Window,
    prop: xproto::Atom,
    kind: xproto::Atom,
) -> Result<Vec<u32>, String> {
    let reply = conn
        .get_property(false, w, prop, kind, 0, 4096)
        .map_err(err)?
        .reply()
        .map_err(err)?;
    Ok(reply.value32().map(|v| v.collect()).unwrap_or_default())
}

fn get_atoms(
    conn: &RustConnection,
    w: Window,
    prop: xproto::Atom,
) -> Result<Vec<xproto::Atom>, String> {
    get_u32s(conn, w, prop, AtomEnum::ATOM.into())
}

fn get_string(
    conn: &RustConnection,
    w: Window,
    prop: xproto::Atom,
    kind: xproto::Atom,
) -> Option<String> {
    let reply = conn
        .get_property(false, w, prop, kind, 0, 4096)
        .ok()?
        .reply()
        .ok()?;
    (reply.format == 8).then(|| String::from_utf8_lossy(&reply.value).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(family: u16, address: &[u8], number: &[u8], name: &[u8], data: &[u8]) -> Vec<u8> {
        let mut v = family.to_be_bytes().to_vec();
        for f in [address, number, name, data] {
            v.extend((f.len() as u16).to_be_bytes());
            v.extend(f);
        }
        v
    }

    #[test]
    fn xauthority_picks_the_cookie_of_the_display() {
        let mut file = entry(256, b"host", b"1", b"MIT-MAGIC-COOKIE-1", &[1; 16]);
        file.extend(entry(256, b"host", b"0", b"XDM-AUTHORIZATION-1", &[9; 8]));
        file.extend(entry(256, b"host", b"0", b"MIT-MAGIC-COOKIE-1", &[2; 16]));
        assert_eq!(
            parse_xauthority(&file, 0),
            Some((b"MIT-MAGIC-COOKIE-1".to_vec(), vec![2; 16]))
        );
        assert_eq!(parse_xauthority(&file, 1).unwrap().1, vec![1; 16]);
        assert_eq!(parse_xauthority(&file, 7), None);
        assert_eq!(parse_xauthority(&file[..5], 0), None, "truncated");
        let wild = entry(65535, b"", b"", b"MIT-MAGIC-COOKIE-1", &[3; 16]);
        assert_eq!(parse_xauthority(&wild, 5).unwrap().1, vec![3; 16]);
    }

    #[test]
    fn geometry_helpers() {
        let a = Area {
            x: 0,
            y: 0,
            w: 100,
            h: 100,
        };
        assert!(close(
            a,
            Area {
                x: 2,
                y: -1,
                w: 101,
                h: 98
            }
        ));
        assert!(!close(a, Area { x: 3, ..a }));
        assert!(contains(a, 50, 99) && !contains(a, 100, 50));
    }
}
