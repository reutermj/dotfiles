//! Keeps an X session's screen awake while applications ask it to.
//!
//! Video players and browsers ask the desktop not to blank the screen through the
//! `org.freedesktop.ScreenSaver` D-Bus interface. Full desktops provide it; a bare window manager
//! such as i3 does not, so those requests fail and the screen blanks mid-video. This daemon
//! provides the interface and, while any application holds an inhibition, suspends the X server's
//! screensaver and DPMS timers.

use std::collections::HashMap;
use std::error::Error;
use std::sync::{Arc, Mutex};

use x11rb::connection::Connection;
use x11rb::protocol::screensaver::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, ScreenSaver as ScreenSaverMode};
use x11rb::rust_connection::RustConnection;
use zbus::blocking::connection;
use zbus::blocking::fdo::DBusProxy;
use zbus::fdo::RequestNameFlags;
use zbus::interface;
use zbus::message::Header;

const BUS_NAME: &str = "org.freedesktop.ScreenSaver";

/// Applications use either object path.
const OBJECT_PATHS: [&str; 2] = ["/org/freedesktop/ScreenSaver", "/ScreenSaver"];

/// The inhibitions currently held, and the X connection used to enforce them.
struct Inhibitions {
    x: RustConnection,
    last_cookie: u32,
    /// The unique bus name of the client holding each inhibition, by cookie.
    holders: HashMap<u32, String>,
}

impl Inhibitions {
    fn add(&mut self, holder: String) -> u32 {
        // Cookie 0 is avoided because some clients treat it as "no inhibition".
        self.last_cookie = self.last_cookie.wrapping_add(1).max(1);
        if self.holders.is_empty() {
            self.suspend_screensaver(true);
        }
        self.holders.insert(self.last_cookie, holder);
        self.last_cookie
    }

    fn remove_where(&mut self, released: impl Fn(u32, &str) -> bool) {
        let was_inhibited = !self.holders.is_empty();
        self.holders.retain(|&cookie, holder| !released(cookie, holder));
        if was_inhibited && self.holders.is_empty() {
            self.suspend_screensaver(false);
        }
    }

    fn suspend_screensaver(&self, suspend: bool) {
        // The X server suspends DPMS along with the screensaver, and lifts the suspension when
        // this connection closes, so a crash cannot leave the screen awake for good.
        let sent = self.x.screensaver_suspend(suspend.into()).map_err(Into::into).and_then(|c| c.check());
        match sent {
            Ok(()) => eprintln!("stayawake: screensaver {}", if suspend { "suspended" } else { "resumed" }),
            Err(e) => eprintln!("stayawake: could not change the X screensaver: {e}"),
        }
    }

    fn reset_idle_timer(&self) {
        let sent = self.x.force_screen_saver(ScreenSaverMode::RESET).map(|_| ()).and_then(|()| self.x.flush());
        if let Err(e) = sent {
            eprintln!("stayawake: could not reset the X idle timer: {e}");
        }
    }
}

struct ScreenSaver(Arc<Mutex<Inhibitions>>);

#[interface(name = "org.freedesktop.ScreenSaver")]
impl ScreenSaver {
    #[zbus(name = "Inhibit")]
    fn inhibit(&self, #[zbus(header)] header: Header<'_>, application_name: &str, reason_for_inhibit: &str) -> u32 {
        let holder = header.sender().map(|s| s.to_string()).unwrap_or_default();
        let cookie = self.0.lock().unwrap().add(holder);
        eprintln!("stayawake: {application_name} inhibits ({reason_for_inhibit}), cookie {cookie}");
        cookie
    }

    #[zbus(name = "UnInhibit")]
    fn un_inhibit(&self, cookie: u32) {
        self.0.lock().unwrap().remove_where(|c, _| c == cookie);
        eprintln!("stayawake: cookie {cookie} released");
    }

    #[zbus(name = "SimulateUserActivity")]
    fn simulate_user_activity(&self) {
        self.0.lock().unwrap().reset_idle_timer();
    }

    /// Whether the screensaver is showing; with nothing drawn but a blank screen, never.
    #[zbus(name = "GetActive")]
    fn get_active(&self) -> bool {
        false
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let (x, _screen) = x11rb::connect(None)?;
    x.screensaver_query_version(1, 1)?.reply()?;
    let inhibitions = Arc::new(Mutex::new(Inhibitions { x, last_cookie: 0, holders: HashMap::new() }));

    let mut builder = connection::Builder::session()?;
    for path in OBJECT_PATHS {
        builder = builder.serve_at(path, ScreenSaver(inhibitions.clone()))?;
    }
    let bus = builder.build()?;
    // zbus's default name request lets a later instance take the name over, leaving this one
    // running but unreachable. Without AllowReplacement the first instance keeps it, and a later
    // one fails with NameTaken.
    bus.request_name_with_flags(BUS_NAME, RequestNameFlags::DoNotQueue.into())?;

    // An application that exits or crashes without calling UnInhibit loses its inhibitions when
    // its bus name disappears.
    for change in DBusProxy::new(&bus)?.receive_name_owner_changed()? {
        let args = change.args()?;
        if args.new_owner().is_none() {
            let gone = args.name().to_string();
            inhibitions.lock().unwrap().remove_where(|_, holder| holder == gone);
        }
    }
    Ok(())
}
