//! JNI entry points for the Android shell.
//!
//! Exposes node lifecycle, event polling, pairing confirmation, clipboard sync,
//! and file/text sharing to Kotlin via JNI.

#![allow(unsafe_code)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::EnvUnowned;

use crate::device::DeviceType;
use crate::node::{Node, NodeConfig, NodeEvent};
use crate::plugin::battery::{BatteryPlugin, BatteryStatus};
use crate::plugin::clipboard::{ClipboardAccess, ClipboardPlugin, CLIPBOARD_SET};
use crate::plugin::findmyphone::{FindMyPhoneEvent, FindMyPhonePlugin};
use crate::plugin::lock::{LockEvent, LockPlugin};
use crate::plugin::media::{MediaCommand, MediaEvent, MediaPlugin, NowPlaying};
use crate::plugin::notification::{NotificationEvent, NotificationPayload, NotificationPlugin};
use crate::plugin::ping::{PingEvent, PingPlugin};
use crate::plugin::remoteinput::{InputEvent, RemoteInputPlugin};
use crate::plugin::share::{ShareEvent, SharePlugin};
use crate::protocol::Packet;
use crate::store::load_or_create;
use crate::transport::error::Result;

/// Lowercase hexadecimal.
///
/// Used for values that may contain `|`, the field delimiter of the event
/// strings. A notification id does: `0|com.whatsapp|1|null|10043`.
fn hex_encode(value: &str) -> String {
    value.bytes().map(|b| format!("{b:02x}")).collect()
}

/// A log writer for Android.
///
/// The core logs through `tracing`, and a phone has no terminal: the output
/// goes to logcat, which `adb logcat -s CoSyncCore` can read. On other
/// platforms it goes to stderr, so the code still compiles and can be checked
/// on a development machine.
#[derive(Clone, Copy, Debug, Default)]
struct AndroidLog;

impl std::io::Write for AndroidLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        #[cfg(target_os = "android")]
        {
            const TAG: &[u8] = b"CoSyncCore\0";
            const PRIORITY_DEBUG: i32 = 3;

            unsafe extern "C" {
                fn __android_log_write(
                    prio: i32,
                    tag: *const std::ffi::c_char,
                    text: *const std::ffi::c_char,
                ) -> i32;
            }

            // logcat wants NUL terminated strings.
            let mut text = buf.to_vec();
            text.push(0);

            // SAFETY: both pointers refer to NUL terminated buffers that
            // outlive the call.
            unsafe {
                __android_log_write(PRIORITY_DEBUG, TAG.as_ptr().cast(), text.as_ptr().cast());
            }
        }

        #[cfg(not(target_os = "android"))]
        {
            eprint!("{}", String::from_utf8_lossy(buf));
        }

        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::writer::MakeWriter<'a> for AndroidLog {
    type Writer = AndroidLog;

    fn make_writer(&'a self) -> Self::Writer {
        AndroidLog
    }
}

/// Starts the logging, once per process.
fn init_logging() {
    let _ = tracing_subscriber::fmt()
        .with_writer(AndroidLog)
        .with_ansi(false)
        .with_target(false)
        .with_max_level(tracing::Level::DEBUG)
        .try_init();
}

/// A simple in-memory clipboard for Android.
///
/// On Android, background clipboard writes from the network land here and are
/// fetched by the Kotlin shell, while user clipboard writes from the tile or
/// foreground service are pushed into the node.
#[derive(Debug, Default)]
pub struct MemoryClipboard {
    text: Mutex<Option<String>>,
    version: Mutex<u64>,
}

impl MemoryClipboard {
    /// Creates a new in-memory clipboard.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl ClipboardAccess for MemoryClipboard {
    fn read(&self) -> Option<String> {
        self.text.lock().ok()?.clone()
    }

    fn write(&self, new_text: &str) -> Result<()> {
        if let Ok(mut text) = self.text.lock() {
            *text = Some(new_text.to_owned());
        }
        if let Ok(mut ver) = self.version.lock() {
            *ver = ver.wrapping_add(1);
        }
        Ok(())
    }

    fn change_token(&self) -> Option<u64> {
        self.version.lock().ok().map(|v| *v)
    }
}

/// Holds the runtime and node state for the active Android session.
struct AndroidNodeState {
    _runtime: tokio::runtime::Runtime,
    node: Mutex<Option<Node>>,
    clipboard: Arc<MemoryClipboard>,
    share: SharePlugin,
    notification: NotificationPlugin,
    events_rx: Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<NodeEvent>>>,
    share_rx: Mutex<Option<tokio::sync::broadcast::Receiver<ShareEvent>>>,
    notification_rx: Mutex<Option<tokio::sync::broadcast::Receiver<NotificationEvent>>>,
    findmyphone_rx: Mutex<Option<tokio::sync::broadcast::Receiver<FindMyPhoneEvent>>>,
    ping_rx: Mutex<Option<tokio::sync::broadcast::Receiver<PingEvent>>>,
    lock_rx: Mutex<Option<tokio::sync::broadcast::Receiver<LockEvent>>>,
    media_rx: Mutex<Option<tokio::sync::broadcast::Receiver<MediaEvent>>>,
    media: MediaPlugin,
    remoteinput: RemoteInputPlugin,
    battery: BatteryPlugin,
    ping: PingPlugin,
    last_polled_clipboard_ver: Mutex<u64>,
    /// Answers a pairing that is waiting for the user.
    pairing: Mutex<Option<tokio::sync::oneshot::Sender<bool>>>,
    /// What the pairing task reports to the Kotlin shell.
    pairing_events: Mutex<std::collections::VecDeque<String>>,
}

static NODE_STATE: OnceLock<AndroidNodeState> = OnceLock::new();

/// Initialises the CoSync core runtime on Android.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeInit<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_data_dir: JString<'caller>,
    j_device_name: JString<'caller>,
    j_download_dir: JString<'caller>,
    j_use_lan: jboolean,
) -> jboolean {
    if NODE_STATE.get().is_some() {
        return JNI_TRUE;
    }

    init_logging();

    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let data_dir_str = j_data_dir.to_string();
            let name_str = j_device_name.to_string();
            let download_dir_str = j_download_dir.to_string();

            // Override CoSync data directory to app's internal filesDir
            std::env::set_var(crate::store::paths::DATA_DIR_ENV, &data_dir_str);

            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(_) => return Ok(JNI_FALSE),
            };

            let clipboard = Arc::new(MemoryClipboard::new());
            let share = SharePlugin::new(PathBuf::from(download_dir_str));
            let share_rx = share.subscribe();
            let notification = NotificationPlugin::new();
            let notification_rx = notification.subscribe();

            let findmyphone = FindMyPhonePlugin::new();
            let findmyphone_rx = findmyphone.subscribe();

            let battery = BatteryPlugin::new();
            let ping = PingPlugin::new();
            let ping_rx = ping.subscribe();

            let lock = LockPlugin::new();
            let lock_rx = lock.subscribe();

            let media = MediaPlugin::new();
            let media_rx = media.subscribe();

            let remoteinput = RemoteInputPlugin::new();

            let config = NodeConfig {
                name: name_str,
                device_type: DeviceType::Phone,
                port: 0,
                accept_first: false,
                use_lan: j_use_lan != JNI_FALSE,
            };

            let clipboard_clone = Arc::clone(&clipboard);
            let share_clone = share.clone();
            let notification_clone = notification.clone();

            let (node, events_rx) = match runtime.block_on(async {
                let builder = Node::builder(config)
                    .plugin(Box::new(ClipboardPlugin::new(clipboard_clone)))
                    .plugin(Box::new(share_clone))
                    .plugin(Box::new(notification_clone))
                    .plugin(Box::new(findmyphone))
                    .plugin(Box::new(battery.clone()))
                    .plugin(Box::new(ping.clone()))
                    .plugin(Box::new(lock))
                    .plugin(Box::new(media.clone()))
                    .plugin(Box::new(remoteinput.clone()));
                let mut started = builder.start().await.ok()?;
                let events = started.take_events()?;
                Some((started, events))
            }) {
                Some(res) => res,
                None => return Ok(JNI_FALSE),
            };

            let state = AndroidNodeState {
                _runtime: runtime,
                node: Mutex::new(Some(node)),
                clipboard,
                share,
                notification,
                events_rx: Mutex::new(Some(events_rx)),
                share_rx: Mutex::new(Some(share_rx)),
                notification_rx: Mutex::new(Some(notification_rx)),
                findmyphone_rx: Mutex::new(Some(findmyphone_rx)),
                ping_rx: Mutex::new(Some(ping_rx)),
                lock_rx: Mutex::new(Some(lock_rx)),
                media_rx: Mutex::new(Some(media_rx)),
                media,
                remoteinput,
                battery,
                ping,
                last_polled_clipboard_ver: Mutex::new(0),
                pairing: Mutex::new(None),
                pairing_events: Mutex::new(std::collections::VecDeque::new()),
            };

            let _ = NODE_STATE.set(state);
            Ok(JNI_TRUE)
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Returns the device ID of this node, or empty string if not initialised.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeGetDeviceId<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> jstring {
    let outcome = unowned_env.with_env(|env| -> std::result::Result<_, jni::errors::Error> {
        let id_str = match crate::store::paths::identity_path()
            .ok()
            .and_then(|p| load_or_create(&p).ok())
        {
            Some(ident) => ident.device_id(),
            None => String::new(),
        };

        let jstr = JString::from_str(env, id_str)?;
        Ok(jstr.into_raw())
    });

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Sends input to every connected peer, which turns it into real events.
fn send_input(state: &AndroidNodeState, event: &InputEvent) -> bool {
    let Ok(lock) = state.node.lock() else {
        return false;
    };
    let Some(node) = lock.as_ref() else {
        return false;
    };

    let sender = node.plugin_sender();
    let mut sent = false;
    for peer in node.peers() {
        let ok = state
            .remoteinput
            .send(&sender, &peer.device_id, event)
            .is_ok();
        sent = sent || ok;
    }
    sent
}

/// Moves the pointer of the peer by a delta.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeSendInputMove<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_dx: jni::sys::jdouble,
    j_dy: jni::sys::jdouble,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let Some(state) = NODE_STATE.get() else {
                return Ok(JNI_FALSE);
            };
            let sent = send_input(state, &InputEvent::Move { dx: j_dx, dy: j_dy });
            Ok(if sent { JNI_TRUE } else { JNI_FALSE })
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Clicks a button on the peer: 0 is left, 1 is right.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeSendInputClick<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_button: jni::sys::jint,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let Some(state) = NODE_STATE.get() else {
                return Ok(JNI_FALSE);
            };
            let sent = send_input(
                state,
                &InputEvent::Click {
                    button: j_button.clamp(0, 1) as u8,
                },
            );
            Ok(if sent { JNI_TRUE } else { JNI_FALSE })
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Scrolls on the peer.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeSendInputScroll<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_dx: jni::sys::jdouble,
    j_dy: jni::sys::jdouble,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let Some(state) = NODE_STATE.get() else {
                return Ok(JNI_FALSE);
            };
            let sent = send_input(state, &InputEvent::Scroll { dx: j_dx, dy: j_dy });
            Ok(if sent { JNI_TRUE } else { JNI_FALSE })
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Types text on the peer.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeSendInputText<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_text: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let text = j_text.to_string();
            if text.is_empty() {
                return Ok(JNI_FALSE);
            }

            let Some(state) = NODE_STATE.get() else {
                return Ok(JNI_FALSE);
            };
            let sent = send_input(
                state,
                &InputEvent::Key {
                    keysym: 0,
                    pressed: true,
                    text: Some(text),
                },
            );
            Ok(if sent { JNI_TRUE } else { JNI_FALSE })
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Reports what this device is playing to every connected peer.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeSendMediaInfo<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_title: JString<'caller>,
    j_artist: JString<'caller>,
    j_album: JString<'caller>,
    j_playing: jboolean,
    j_position: jlong,
    j_duration: jlong,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let Some(state) = NODE_STATE.get() else {
                return Ok(JNI_FALSE);
            };
            let Ok(lock) = state.node.lock() else {
                return Ok(JNI_FALSE);
            };
            let Some(node) = lock.as_ref() else {
                return Ok(JNI_FALSE);
            };

            let now_playing = NowPlaying {
                title: j_title.to_string(),
                artist: j_artist.to_string(),
                album: j_album.to_string(),
                playing: j_playing != JNI_FALSE,
                position_ms: j_position.max(0) as u64,
                duration_ms: j_duration.max(0) as u64,
            };

            let sender = node.plugin_sender();
            let mut sent = false;
            for peer in node.peers() {
                let ok = state
                    .media
                    .send_info(&sender, &peer.device_id, &now_playing)
                    .is_ok();
                sent = sent || ok;
            }

            Ok(if sent { JNI_TRUE } else { JNI_FALSE })
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Sends a media command from this device.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeSendMediaCommand<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_device_id: JString<'caller>,
    j_command: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let device_id = j_device_id.to_string();
            let command = j_command.to_string();

            let Some(state) = NODE_STATE.get() else {
                return Ok(JNI_FALSE);
            };
            let Ok(lock) = state.node.lock() else {
                return Ok(JNI_FALSE);
            };
            let Some(node) = lock.as_ref() else {
                return Ok(JNI_FALSE);
            };

            let Some(command) = MediaCommand::parse(&command) else {
                return Ok(JNI_FALSE);
            };

            let ok = state
                .media
                .send_command(&node.plugin_sender(), &device_id, command)
                .is_ok();
            Ok(if ok { JNI_TRUE } else { JNI_FALSE })
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Reports this device's battery to every connected peer.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeSendBattery<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_level: jni::sys::jint,
    j_charging: jboolean,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let Some(state) = NODE_STATE.get() else {
                return Ok(JNI_FALSE);
            };

            let lock = match state.node.lock() {
                Ok(l) => l,
                Err(_) => return Ok(JNI_FALSE),
            };
            let Some(node) = lock.as_ref() else {
                return Ok(JNI_FALSE);
            };

            let level = j_level.clamp(0, 100) as u8;
            let charging = j_charging != JNI_FALSE;

            let sender = node.plugin_sender();
            let mut sent = false;
            for peer in node.peers() {
                let ok = state
                    .battery
                    .send_status(
                        &sender,
                        &peer.device_id,
                        BatteryStatus {
                            level,
                            charging,
                            low: level <= 15 && !charging,
                        },
                    )
                    .is_ok();
                sent = sent || ok;
            }

            Ok(if sent { JNI_TRUE } else { JNI_FALSE })
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Pings one device.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeSendPing<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_device_id: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let device_id = j_device_id.to_string();

            let Some(state) = NODE_STATE.get() else {
                return Ok(JNI_FALSE);
            };
            let lock = match state.node.lock() {
                Ok(l) => l,
                Err(_) => return Ok(JNI_FALSE),
            };
            let Some(node) = lock.as_ref() else {
                return Ok(JNI_FALSE);
            };

            let ok = state
                .ping
                .ping(&node.plugin_sender(), &device_id, "Ping from Android")
                .is_ok();
            Ok(if ok { JNI_TRUE } else { JNI_FALSE })
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Generates a pairing code to show on this device.
///
/// The code is returned grouped for reading (`abcd-efgh-ijkl-mnop`). Passing
/// it back to `nativeStartPairing` starts the pairing, so the user only has
/// to type it on the other device.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeGeneratePairCode<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> jstring {
    let outcome = unowned_env.with_env(|env| -> std::result::Result<jstring, jni::errors::Error> {
        let code = crate::pairing::generate_code()
            .map(|code| crate::pairing::group(&code))
            .unwrap_or_default();

        let jstr = JString::from_str(env, code)?;
        Ok(jstr.into_raw())
    });

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Starts pairing with a code the user typed.
///
/// The result is reported through `nativePollEvent`:
/// `PAIRING_READY|<sas>|<peerName>|<peerId>` asks the user to compare the code,
/// `PAIRING_DONE|<peerId>|<peerName>` means the device was paired, and
/// `PAIRING_FAILED|<error>` means it was not.
///
/// Returns false when a pairing is already running or the node is not up.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeStartPairing<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_code: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let code = j_code.to_string();

            let Some(state) = NODE_STATE.get() else {
                return Ok(JNI_FALSE);
            };

            let (confirm_tx, confirm_rx) = tokio::sync::oneshot::channel();

            {
                let Ok(mut slot) = state.pairing.lock() else {
                    return Ok(JNI_FALSE);
                };
                if slot.is_some() {
                    // One pairing at a time.
                    return Ok(JNI_FALSE);
                }
                *slot = Some(confirm_tx);
            }

            state
                ._runtime
                .spawn(run_pairing_task(state, code, confirm_rx));

            Ok(JNI_TRUE)
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Answers the pairing that is waiting for the user.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeConfirmPairingCode<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_accept: jboolean,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let Some(state) = NODE_STATE.get() else {
                return Ok(JNI_FALSE);
            };

            let Ok(mut slot) = state.pairing.lock() else {
                return Ok(JNI_FALSE);
            };

            match slot.take() {
                Some(sender) => {
                    let _ = sender.send(j_accept != JNI_FALSE);
                    Ok(JNI_TRUE)
                }
                None => Ok(JNI_FALSE),
            }
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Puts a pairing event in the queue the Kotlin shell polls.
fn push_pairing_event(state: &AndroidNodeState, event: String) {
    if let Ok(mut queue) = state.pairing_events.lock() {
        queue.push_back(event);
        while queue.len() > 32 {
            queue.pop_front();
        }
    }
}

/// Pairs with a device and reports the progress.
async fn run_pairing_task(
    state: &'static AndroidNodeState,
    code: String,
    confirm_rx: tokio::sync::oneshot::Receiver<bool>,
) {
    use std::time::Duration;

    let outcome = async {
        let identity = load_or_create(&crate::store::identity_path()?)?;
        let trust_path = crate::store::trust_store_path()?;
        let mut trust = crate::device::TrustStore::load(&trust_path)?;

        let request = crate::pairing::PairingRequest {
            code: &code,
            name: "Android",
            device_type: DeviceType::Phone,
            capabilities_in: Vec::new(),
            capabilities_out: Vec::new(),
            brokers: &crate::transport::wan::broker::DEFAULT_BROKERS,
            timeout: Duration::from_secs(120),
        };

        let peer = crate::pairing::run_pairing(&identity, request, |peer, sas| async move {
            push_pairing_event(
                state,
                format!(
                    "PAIRING_READY|{sas}|{}|{}",
                    hex_encode(&peer.name),
                    peer.device_id
                ),
            );
            confirm_rx.await.unwrap_or(false)
        })
        .await?;

        trust.pin(crate::device::TrustedPeer {
            device_id: peer.device_id.clone(),
            signing_public: peer.signing_public,
            agreement_public: peer.agreement_public,
            name: peer.name.clone(),
            device_type: peer.device_type,
            paired_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        });
        trust.save(&trust_path)?;

        Ok::<_, crate::transport::TransportError>(peer)
    }
    .await;

    match outcome {
        Ok(peer) => push_pairing_event(
            state,
            format!("PAIRING_DONE|{}|{}", peer.device_id, peer.name),
        ),
        Err(error) => push_pairing_event(state, format!("PAIRING_FAILED|{error}")),
    }

    if let Ok(mut slot) = state.pairing.lock() {
        *slot = None;
    }
}

/// Polls for the next pending event (NodeEvent or ShareEvent) as a delimited string.
/// Returns empty string if no event is currently available.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativePollEvent<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> jstring {
    let outcome = unowned_env.with_env(|env| -> std::result::Result<_, jni::errors::Error> {
        let state = match NODE_STATE.get() {
            Some(s) => s,
            None => {
                let empty = JString::from_str(env, "")?;
                return Ok(empty.into_raw());
            }
        };

        // 0. Pairing progress, which is generated by a background task.
        if let Ok(mut queue) = state.pairing_events.lock() {
            if let Some(event) = queue.pop_front() {
                let jstr = JString::from_str(env, event)?;
                return Ok(jstr.into_raw());
            }
        }

        // 1. Check Clipboard updates
        if let Ok(mut last_ver_guard) = state.last_polled_clipboard_ver.lock() {
            let current_ver = state.clipboard.change_token().unwrap_or(0);
            if current_ver > *last_ver_guard {
                *last_ver_guard = current_ver;
                if let Some(text) = state.clipboard.read() {
                    let jstr = JString::from_str(env, format!("CLIPBOARD_RECEIVED|{text}"))?;
                    return Ok(jstr.into_raw());
                }
            }
        }

        // 1. Check NodeEvent
        if let Ok(mut lock) = state.events_rx.lock() {
            if let Some(rx) = lock.as_mut() {
                if let Ok(event) = rx.try_recv() {
                    let msg = match event {
                        NodeEvent::PeerConnected(peer) => {
                            // The name is user supplied and may contain the
                            // '|' delimiter, so it is hex encoded.
                            format!(
                                "CONNECTED|{}|{}|{}",
                                peer.device_id,
                                hex_encode(&peer.name),
                                peer.device_type
                            )
                        }
                        NodeEvent::PeerDisconnected { device_id } => {
                            format!("DISCONNECTED|{device_id}")
                        }
                        NodeEvent::PairingNeeded { device_id, code } => {
                            format!("PAIRING_NEEDED|{device_id}|{code}")
                        }
                        NodeEvent::Paired { device_id } => {
                            format!("PAIRED|{device_id}")
                        }
                        NodeEvent::PairingExpired { device_id } => {
                            format!("PAIRING_EXPIRED|{device_id}")
                        }
                        NodeEvent::Notice(notice) => {
                            format!("NOTICE|{notice}")
                        }
                        NodeEvent::DeviceList(devices) => {
                            // The name is hex encoded: it is user supplied and
                            // may contain the delimiter.
                            let mut line = format!("DEVICES|{}", devices.len());
                            for device in &devices {
                                let name: String = device
                                    .name
                                    .as_bytes()
                                    .iter()
                                    .map(|b| format!("{b:02x}"))
                                    .collect();
                                line.push_str(&format!(
                                    "|{}|{}|{}|{}|{}",
                                    device.device_id,
                                    name,
                                    device.device_type.as_str(),
                                    if device.connected { 1 } else { 0 },
                                    if device.paired { 1 } else { 0 },
                                ));
                            }
                            line
                        }
                        _ => String::new(),
                    };
                    if !msg.is_empty() {
                        let jstr = JString::from_str(env, msg)?;
                        return Ok(jstr.into_raw());
                    }
                }
            }
        }

        // 2. Check FindMyPhoneEvent
        if let Ok(mut lock) = state.findmyphone_rx.lock() {
            if let Some(rx) = lock.as_mut() {
                if let Ok(event) = rx.try_recv() {
                    let msg = match event {
                        FindMyPhoneEvent::Ring { device_id } => {
                            format!("FIND_MY_PHONE|{device_id}")
                        }
                        FindMyPhoneEvent::Stop { device_id } => {
                            format!("FIND_MY_PHONE_STOP|{device_id}")
                        }
                    };
                    let jstr = JString::from_str(env, msg)?;
                    return Ok(jstr.into_raw());
                }
            }
        }

        // 3. Check PingEvent
        if let Ok(mut lock) = state.ping_rx.lock() {
            if let Some(rx) = lock.as_mut() {
                if let Ok(event) = rx.try_recv() {
                    let msg = match event {
                        PingEvent::Received { device_id, message } => {
                            format!("PING|{device_id}|{message}")
                        }
                    };
                    let jstr = JString::from_str(env, msg)?;
                    return Ok(jstr.into_raw());
                }
            }
        }

        // 4. Check LockEvent
        if let Ok(mut lock) = state.lock_rx.lock() {
            if let Some(rx) = lock.as_mut() {
                if let Ok(event) = rx.try_recv() {
                    let msg = match event {
                        LockEvent::Requested { device_id, lock } => {
                            format!("LOCK|{device_id}|{}", if lock { 1 } else { 0 })
                        }
                    };
                    let jstr = JString::from_str(env, msg)?;
                    return Ok(jstr.into_raw());
                }
            }
        }

        // 5. Check MediaEvent
        if let Ok(mut lock) = state.media_rx.lock() {
            if let Some(rx) = lock.as_mut() {
                if let Ok(event) = rx.try_recv() {
                    let msg = match event {
                        MediaEvent::Command { device_id, command } => {
                            format!("MEDIA_COMMAND|{device_id}|{}", command.as_str())
                        }
                        MediaEvent::Info {
                            device_id,
                            now_playing,
                        } => {
                            // Title and artist are free text and may contain
                            // the '|' delimiter, so they are hex encoded.
                            format!(
                                "MEDIA_INFO|{device_id}|{}|{}|{}|{}",
                                hex_encode(&now_playing.title),
                                hex_encode(&now_playing.artist),
                                now_playing.playing,
                                now_playing.position_ms
                            )
                        }
                    };
                    let jstr = JString::from_str(env, msg)?;
                    return Ok(jstr.into_raw());
                }
            }
        }

        // 6. Check ShareEvent
        if let Ok(mut lock) = state.share_rx.lock() {
            if let Some(rx) = lock.as_mut() {
                if let Ok(share_event) = rx.try_recv() {
                    let msg = match share_event {
                        ShareEvent::Received {
                            kind,
                            name,
                            path,
                            content,
                            size,
                            ..
                        } => {
                            let payload = path
                                .map(|p| p.display().to_string())
                                .or(content)
                                .unwrap_or_default();
                            // Both fields are free text: a file name can hold
                            // the delimiter, and so can shared text.
                            format!(
                                "SHARE_RECEIVED|{kind}|{}|{}|{size}",
                                hex_encode(&name),
                                hex_encode(&payload)
                            )
                        }
                        ShareEvent::Completed { id } => {
                            format!("SHARE_COMPLETED|{id}")
                        }
                        ShareEvent::Failed { id, error } => {
                            format!("SHARE_FAILED|{id}|{error}")
                        }
                        _ => String::new(),
                    };
                    if !msg.is_empty() {
                        let jstr = JString::from_str(env, msg)?;
                        return Ok(jstr.into_raw());
                    }
                }
            }
        }

        // 3. Check NotificationEvent
        if let Ok(mut lock) = state.notification_rx.lock() {
            if let Some(rx) = lock.as_mut() {
                if let Ok(notif_event) = rx.try_recv() {
                    let msg = match notif_event {
                        NotificationEvent::Posted {
                            device_id,
                            notification,
                        } => {
                            let conv = notification.conversation_title.unwrap_or_default();
                            format!(
                                "NOTIFICATION_POSTED|{device_id}|{}|{}|{}|{}|{}|{}|{}|{conv}",
                                hex_encode(&notification.id),
                                notification.package_name,
                                notification.app_name,
                                hex_encode(&notification.title),
                                hex_encode(&notification.text),
                                notification.timestamp,
                                if notification.can_reply { 1 } else { 0 }
                            )
                        }
                        NotificationEvent::Dismissed { device_id, id } => {
                            format!("NOTIFICATION_DISMISSED|{device_id}|{}", hex_encode(&id))
                        }
                        NotificationEvent::ReplyReceived { device_id, reply } => {
                            format!(
                                "NOTIFICATION_REPLY|{device_id}|{}|{}",
                                hex_encode(&reply.id),
                                reply.text
                            )
                        }
                    };
                    if !msg.is_empty() {
                        let jstr = JString::from_str(env, msg)?;
                        return Ok(jstr.into_raw());
                    }
                }
            }
        }

        let empty = JString::from_str(env, "")?;
        Ok(empty.into_raw())
    });

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Confirms pairing with a peer device.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeConfirmPairing<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_device_id: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let device_id = j_device_id.to_string();

            let state = match NODE_STATE.get() {
                Some(s) => s,
                None => return Ok(JNI_FALSE),
            };

            let lock = match state.node.lock() {
                Ok(l) => l,
                Err(_) => return Ok(JNI_FALSE),
            };

            if let Some(node) = lock.as_ref() {
                if node.confirm_pairing(&device_id).is_ok() {
                    return Ok(JNI_TRUE);
                }
            }

            Ok(JNI_FALSE)
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Forgets a device: it is unpinned and disconnected, so it has to be paired
/// again before it can reconnect.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeForgetDevice<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_device_id: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let device_id = j_device_id.to_string();

            let Some(state) = NODE_STATE.get() else {
                return Ok(JNI_FALSE);
            };

            let Ok(lock) = state.node.lock() else {
                return Ok(JNI_FALSE);
            };

            match lock.as_ref() {
                Some(node) if node.forget_device(&device_id).is_ok() => Ok(JNI_TRUE),
                _ => Ok(JNI_FALSE),
            }
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Rejects pairing with a peer device.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeRejectPairing<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_device_id: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let device_id = j_device_id.to_string();

            let state = match NODE_STATE.get() {
                Some(s) => s,
                None => return Ok(JNI_FALSE),
            };

            let lock = match state.node.lock() {
                Ok(l) => l,
                Err(_) => return Ok(JNI_FALSE),
            };

            if let Some(node) = lock.as_ref() {
                if node.reject_pairing(&device_id).is_ok() {
                    return Ok(JNI_TRUE);
                }
            }

            Ok(JNI_FALSE)
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Sends clipboard text to a specific peer (or all connected peers if device_id is empty).
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeSendClipboard<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_device_id: JString<'caller>,
    j_text: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let device_id = j_device_id.to_string();
            let text = j_text.to_string();

            let state = match NODE_STATE.get() {
                Some(s) => s,
                None => return Ok(JNI_FALSE),
            };

            let lock = match state.node.lock() {
                Ok(l) => l,
                Err(_) => return Ok(JNI_FALSE),
            };

            let node = match lock.as_ref() {
                Some(n) => n,
                None => return Ok(JNI_FALSE),
            };

            let peers_to_send: Vec<String> = if device_id.is_empty() {
                node.peers().into_iter().map(|p| p.device_id).collect()
            } else {
                vec![device_id.clone()]
            };

            for target in &peers_to_send {
                let mut packet = Packet::data(CLIPBOARD_SET);
                packet.body_mut().insert_str("text", &text);
                let _ = node.send(target, packet);
            }

            Ok(JNI_TRUE)
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Sends a file to a target peer asynchronously.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeSendFile<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_device_id: JString<'caller>,
    j_file_path: JString<'caller>,
) -> jstring {
    let outcome = unowned_env.with_env(|env| -> std::result::Result<_, jni::errors::Error> {
        let device_id = j_device_id.to_string();
        let file_path = j_file_path.to_string();

        let state = match NODE_STATE.get() {
            Some(s) => s,
            None => {
                let empty = JString::from_str(env, "")?;
                return Ok(empty.into_raw());
            }
        };

        let (sender, share_clone, targets) = {
            let lock = match state.node.lock() {
                Ok(l) => l,
                Err(_) => {
                    let empty = JString::from_str(env, "")?;
                    return Ok(empty.into_raw());
                }
            };
            let node = match lock.as_ref() {
                Some(n) => n,
                None => {
                    let empty = JString::from_str(env, "")?;
                    return Ok(empty.into_raw());
                }
            };
            let targets: Vec<String> = if device_id.is_empty() {
                node.peers().into_iter().map(|p| p.device_id).collect()
            } else {
                vec![device_id.clone()]
            };
            (node.plugin_sender(), state.share.clone(), targets)
        };

        let target_path = PathBuf::from(file_path);
        tracing::debug!(
            "nativeSendFile device={device_id:?} path={} targets={:?}",
            target_path.display(),
            targets
        );

        tracing::debug!("nativeSendFile: starting the transfer");
        let transfer_res = state._runtime.block_on(async move {
            let mut last_id = String::new();
            for target in &targets {
                if let Ok(id) = share_clone.send_file(&sender, target, &target_path).await {
                    last_id = id;
                }
            }
            if last_id.is_empty() {
                Err(crate::transport::error::TransportError::Unexpected(
                    "transfer failed or no peers connected".into(),
                ))
            } else {
                Ok(last_id)
            }
        });

        match transfer_res {
            Ok(id) => {
                let jstr = JString::from_str(env, id)?;
                Ok(jstr.into_raw())
            }
            Err(_) => {
                let empty = JString::from_str(env, "")?;
                Ok(empty.into_raw())
            }
        }
    });

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Sends text or URL to a target peer.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeSendText<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_device_id: JString<'caller>,
    j_text: JString<'caller>,
    j_is_url: jboolean,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let device_id = j_device_id.to_string();
            let text = j_text.to_string();

            let state = match NODE_STATE.get() {
                Some(s) => s,
                None => return Ok(JNI_FALSE),
            };

            let (sender, share_clone, targets) = {
                let lock = match state.node.lock() {
                    Ok(l) => l,
                    Err(_) => return Ok(JNI_FALSE),
                };
                let node = match lock.as_ref() {
                    Some(n) => n,
                    None => return Ok(JNI_FALSE),
                };
                let targets: Vec<String> = if device_id.is_empty() {
                    node.peers().into_iter().map(|p| p.device_id).collect()
                } else {
                    vec![device_id.clone()]
                };
                (node.plugin_sender(), state.share.clone(), targets)
            };

            let is_url = j_is_url != JNI_FALSE;
            let mut sent_any = false;
            for target in &targets {
                let res = if is_url {
                    share_clone.send_url(&sender, target, &text)
                } else {
                    share_clone.send_text(&sender, target, &text)
                };
                if res.is_ok() {
                    sent_any = true;
                }
            }

            if sent_any {
                Ok(JNI_TRUE)
            } else {
                Ok(JNI_FALSE)
            }
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Returns the current clipboard text stored in memory, or empty string.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeGetClipboardText<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> jstring {
    let outcome = unowned_env.with_env(|env| -> std::result::Result<_, jni::errors::Error> {
        let text = NODE_STATE
            .get()
            .and_then(|s| s.clipboard.read())
            .unwrap_or_default();
        let jstr = JString::from_str(env, text)?;
        Ok(jstr.into_raw())
    });

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Posts an Android notification to connected peers.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativePostNotification<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_id: JString<'caller>,
    j_package: JString<'caller>,
    j_app: JString<'caller>,
    j_title: JString<'caller>,
    j_text: JString<'caller>,
    j_timestamp: jni::sys::jlong,
    j_can_reply: jboolean,
    j_conv_title: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let id = j_id.to_string();
            let package_name = j_package.to_string();
            let app_name = j_app.to_string();
            let title = j_title.to_string();
            let text = j_text.to_string();
            let conv = j_conv_title.to_string();
            let conversation_title = if conv.is_empty() { None } else { Some(conv) };

            let state = match NODE_STATE.get() {
                Some(s) => s,
                None => return Ok(JNI_FALSE),
            };

            let (sender, peers) = {
                let lock = match state.node.lock() {
                    Ok(l) => l,
                    Err(_) => return Ok(JNI_FALSE),
                };
                let node = match lock.as_ref() {
                    Some(n) => n,
                    None => return Ok(JNI_FALSE),
                };
                let peer_ids: Vec<String> = node.peers().into_iter().map(|p| p.device_id).collect();
                (node.plugin_sender(), peer_ids)
            };

            let notification = NotificationPayload {
                id,
                package_name,
                app_name,
                title,
                text,
                timestamp: j_timestamp as u64,
                can_reply: j_can_reply != JNI_FALSE,
                conversation_title,
            };

            let res = state
                .notification
                .post_notification(&sender, None, &peers, notification);

            if res.is_ok() {
                Ok(JNI_TRUE)
            } else {
                Ok(JNI_FALSE)
            }
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Sends a dismiss for a notification from Android to connected peers.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeDismissNotification<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_target_device: JString<'caller>,
    j_id: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let target = j_target_device.to_string();
            let id = j_id.to_string();

            let state = match NODE_STATE.get() {
                Some(s) => s,
                None => return Ok(JNI_FALSE),
            };

            let (sender, targets) = {
                let lock = match state.node.lock() {
                    Ok(l) => l,
                    Err(_) => return Ok(JNI_FALSE),
                };
                let node = match lock.as_ref() {
                    Some(n) => n,
                    None => return Ok(JNI_FALSE),
                };
                let targets: Vec<String> = if target.is_empty() {
                    node.peers().into_iter().map(|p| p.device_id).collect()
                } else {
                    vec![target]
                };
                (node.plugin_sender(), targets)
            };

            let mut sent_any = false;
            for t in &targets {
                if state
                    .notification
                    .dismiss_notification(&sender, t, &id)
                    .is_ok()
                {
                    sent_any = true;
                }
            }

            if sent_any {
                Ok(JNI_TRUE)
            } else {
                Ok(JNI_FALSE)
            }
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Sends a reply from macOS to Android for a specific notification.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeSendNotificationReply<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    j_target_device: JString<'caller>,
    j_id: JString<'caller>,
    j_text: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            let target = j_target_device.to_string();
            let id = j_id.to_string();
            let text = j_text.to_string();

            let state = match NODE_STATE.get() {
                Some(s) => s,
                None => return Ok(JNI_FALSE),
            };

            let sender = {
                let lock = match state.node.lock() {
                    Ok(l) => l,
                    Err(_) => return Ok(JNI_FALSE),
                };
                let node = match lock.as_ref() {
                    Some(n) => n,
                    None => return Ok(JNI_FALSE),
                };
                node.plugin_sender()
            };

            if state
                .notification
                .send_reply(&sender, &target, &id, &text)
                .is_ok()
            {
                Ok(JNI_TRUE)
            } else {
                Ok(JNI_FALSE)
            }
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Shuts down the node.
#[no_mangle]
pub extern "system" fn Java_com_cosync_android_CoSyncNative_nativeShutdown<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(
        |_env| -> std::result::Result<jboolean, jni::errors::Error> {
            if let Some(state) = NODE_STATE.get() {
                if let Ok(lock) = state.node.lock() {
                    if let Some(node) = lock.as_ref() {
                        let _ = node.shutdown();
                    }
                }
            }
            Ok(JNI_TRUE)
        },
    );

    outcome.resolve::<ThrowRuntimeExAndDefault>()
}
