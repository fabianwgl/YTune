// MPRIS over D-Bus (souvlaki + zbus): playerctl, the sound applet, media keys and the lock screen.
// D-Bus calls arrive on souvlaki's own thread. On macOS souvlaki drives Now Playing and the media keys
// (MPNowPlayingInfoCenter, MPRemoteCommandCenter) instead; its commands arrive on the main thread.
use crate::{Config, MediaCmd, MediaInfo};
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};
use std::mem::ManuallyDrop;
use std::time::Duration;

pub struct Controls {
    /// dropped by hand (see `Drop`): on macOS inside an autorelease pool
    c: ManuallyDrop<MediaControls>,
    /// macOS: the track last sent (title, artist, album, cover, whole seconds of duration). souvlaki leaks the
    /// strings and the cover image of every metadata send, so a pause or seek only sends the state.
    #[cfg(target_os = "macos")]
    sent: Option<(String, String, Option<String>, String, u64)>,
}

/// macOS: souvlaki builds autoreleased objects on the calling thread, here a plain Rust thread
/// with no autorelease pool, so they would never be freed. Elsewhere it simply runs.
#[cfg(target_os = "macos")]
fn pooled<T>(f: impl FnOnce() -> T) -> T {
    objc2::rc::autoreleasepool(|_| f())
}
#[cfg(not(target_os = "macos"))]
fn pooled<T>(f: impl FnOnce() -> T) -> T {
    f()
}

impl Controls {
    pub fn start(cfg: Config, on_cmd: Box<dyn Fn(MediaCmd) + Send + Sync>) -> Result<Controls, String> {
        pooled(|| Self::start_inner(cfg, on_cmd))
    }

    fn start_inner(cfg: Config, on_cmd: Box<dyn Fn(MediaCmd) + Send + Sync>) -> Result<Controls, String> {
        let pc = PlatformConfig { dbus_name: cfg.dbus_name, display_name: cfg.display_name, hwnd: None };
        let mut c = MediaControls::new(pc).map_err(|e| format!("{e:?}"))?;
        c.attach(move |ev: MediaControlEvent| {
            let cmd = match ev {
                MediaControlEvent::Toggle => MediaCmd::Toggle,
                MediaControlEvent::Play => MediaCmd::Play,
                MediaControlEvent::Pause => MediaCmd::Pause,
                MediaControlEvent::Stop => MediaCmd::Stop,
                MediaControlEvent::Next => MediaCmd::Next,
                MediaControlEvent::Previous => MediaCmd::Prev,
                MediaControlEvent::SetPosition(MediaPosition(t)) => MediaCmd::SetPosition(t),
                MediaControlEvent::Raise => MediaCmd::Raise,
                MediaControlEvent::Quit => MediaCmd::Quit,
                _ => return,
            };
            on_cmd(cmd);
        })
        .map_err(|e| format!("{e:?}"))?;
        Ok(Controls {
            c: ManuallyDrop::new(c),
            #[cfg(target_os = "macos")]
            sent: None,
        })
    }

    pub fn update(&mut self, m: &MediaInfo) {
        pooled(|| self.update_inner(m))
    }

    fn update_inner(&mut self, m: &MediaInfo) {
        #[cfg(target_os = "macos")]
        let send = {
            let key = (m.title.clone(), m.artist.clone(), m.album.clone(), m.cover_url.clone(), m.duration.max(0.0).round() as u64);
            let new = self.sent.as_ref() != Some(&key);
            if new {
                self.sent = Some(key);
            }
            new
        };
        #[cfg(not(target_os = "macos"))]
        let send = true;
        if !send {
            return self.set_state(m);
        }
        let _ = self.c.set_metadata(MediaMetadata {
            title: Some(&m.title),
            artist: Some(&m.artist),
            album: m.album.as_deref(),
            cover_url: (!m.cover_url.is_empty()).then_some(m.cover_url.as_str()),
            duration: (m.duration > 0.0).then(|| Duration::from_secs_f64(m.duration)),
        });
        self.set_state(m);
    }

    fn set_state(&mut self, m: &MediaInfo) {
        let pos = Some(MediaPosition(Duration::from_secs_f64(m.position.max(0.0))));
        let _ = self.c.set_playback(if m.playing { MediaPlayback::Playing { progress: pos } } else { MediaPlayback::Paused { progress: pos } });
    }

    pub fn clear(&mut self) {
        #[cfg(target_os = "macos")]
        {
            self.sent = None;
        }
        pooled(|| {
            let _ = self.c.set_metadata(MediaMetadata::default());
            let _ = self.c.set_playback(MediaPlayback::Stopped);
        })
    }
}

impl Drop for Controls {
    fn drop(&mut self) {
        // macOS: Control Center would keep showing the track with dead buttons, and souvlaki's own
        // drop (detaching the commands) makes autoreleased objects too
        #[cfg(target_os = "macos")]
        pooled(|| {
            let _ = self.c.set_metadata(MediaMetadata::default());
            let _ = self.c.set_playback(MediaPlayback::Stopped);
            // SAFETY: `c` is dropped only here, once, and not used afterwards
            unsafe { ManuallyDrop::drop(&mut self.c) };
        });
        // SAFETY: as above
        #[cfg(not(target_os = "macos"))]
        unsafe {
            ManuallyDrop::drop(&mut self.c)
        };
    }
}
