//! Windows notifications, for work that ends while nobody's looking at the window.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Notifications being handed to Windows right now.
static SENDING: AtomicUsize = AtomicUsize::new(0);

/// Shows notifications under a program's name and icon.
#[derive(Clone, Copy)]
pub struct Notifier {
    pub program: &'static str,
    pub icon_png: &'static [u8],
}

impl Notifier {
    /// Shows a notification, off this thread. Clicking it while the program runs calls `clicked`, on a thread of
    /// Windows' own. Nothing happens when Windows won't show it, or `CANOPY_NO_NOTIFICATIONS` is set (tests).
    pub fn show(self, title: &str, text: &str, clicked: impl Fn() + Send + Sync + 'static) {
        if std::env::var_os("CANOPY_NO_NOTIFICATIONS").is_some() {
            return;
        }
        let markup = markup(title, text);
        SENDING.fetch_add(1, Ordering::SeqCst);
        std::thread::spawn(move || {
            #[cfg(windows)]
            let _ = toast::show(self, &markup, clicked);
            #[cfg(not(windows))]
            drop((self, markup, clicked));
            SENDING.fetch_sub(1, Ordering::SeqCst);
        });
    }

    /// Waits a moment for notifications still on their way to Windows, so closing doesn't lose the last one.
    pub fn flush() {
        let until = Instant::now() + Duration::from_secs(2);
        while SENDING.load(Ordering::SeqCst) > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// A notification with a title and some text, as Windows wants it.
fn markup(title: &str, text: &str) -> String {
    let escape = |text: &str| {
        let mut out = String::new();
        for c in text.chars().take(300) {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                // Characters XML doesn't allow would lose the whole notification.
                c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => out.push(' '),
                c => out.push(c),
            }
        }
        out
    };
    format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        escape(title),
        escape(text)
    )
}

#[cfg(windows)]
mod toast {
    use super::Notifier;
    use canopy_core::settings::profile_dir;
    use std::sync::Mutex;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    use windows::core::{HSTRING, Result};

    /// The last few shown: a click is only heard while its notification is kept.
    static SHOWN: Mutex<Vec<ToastNotification>> = Mutex::new(Vec::new());

    /// The name Windows knows the program's notifications by. It's only for these: giving it to the process would
    /// split its window from an icon pinned to the taskbar.
    fn id(program: &str) -> String {
        if program == "Canopy" { program.into() } else { format!("Canopy.{}", program.replace(' ', "")) }
    }

    /// Tells Windows the name and icon to put on them (a program that isn't installed says so here).
    fn register(notifier: Notifier, id: &str) -> Result<()> {
        let key = HSTRING::from(format!(r"Software\Classes\AppUserModelId\{id}"));
        let set = |name: &str, value: &str| {
            let value: Vec<u16> = value.encode_utf16().chain([0]).collect();
            // SAFETY: a null-terminated string and its length in bytes, as REG_SZ wants.
            unsafe {
                RegSetKeyValueW(HKEY_CURRENT_USER, &key, &HSTRING::from(name), REG_SZ.0, Some(value.as_ptr().cast()), (value.len() * 2) as u32).ok()
            }
        };
        set("DisplayName", notifier.program)?;
        let icon = profile_dir().join("icons").join(format!("{}.png", notifier.program));
        let there = std::fs::metadata(&icon).is_ok_and(|meta| meta.len() == notifier.icon_png.len() as u64);
        if there || icon.parent().is_some_and(|dir| std::fs::create_dir_all(dir).is_ok()) && std::fs::write(&icon, notifier.icon_png).is_ok() {
            set("IconUri", &icon.to_string_lossy())?;
        }
        Ok(())
    }

    pub fn show(notifier: Notifier, markup: &str, clicked: impl Fn() + Send + Sync + 'static) -> Result<()> {
        let id = id(notifier.program);
        register(notifier, &id)?;
        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from(markup))?;
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            clicked();
            Ok(())
        }))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(id))?.Show(&toast)?;
        if let Ok(mut shown) = SHOWN.lock() {
            shown.push(toast);
            if shown.len() > 8 {
                shown.remove(0);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn each_program_has_its_own_name() {
            assert_eq!((id("Canopy").as_str(), id("File Manager").as_str()), ("Canopy", "Canopy.FileManager"));
        }

        /// Windows reads the notification's markup with file names in it that need escaping.
        #[test]
        fn windows_reads_the_markup() {
            let xml = XmlDocument::new().unwrap();
            let text = super::super::markup("Export finished", "Tom & Jerry <\"final\"> \u{1}\u{ffff}🎬.mp4");
            xml.LoadXml(&HSTRING::from(&text)).expect(&text);
            let texts = xml.GetElementsByTagName(&HSTRING::from("text")).unwrap();
            assert_eq!(texts.Item(1).unwrap().InnerText().unwrap().to_string(), "Tom & Jerry <\"final\">   🎬.mp4");
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_text_is_cut_short() {
        assert!(super::markup("", &"x".repeat(5000)).len() < 500);
    }
}
