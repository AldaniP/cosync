//! JNI entry points for the Android shell.
//!
//! Exposes node lifecycle, event polling, pairing confirmation, clipboard sync,
//! and file/text sharing to Kotlin via JNI.

#![allow(unsafe_code)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jstring, JNI_FALSE, JNI_TRUE};
use jni::EnvUnowned;

use crate::device::DeviceType;
use crate::node::{Node, NodeConfig, NodeEvent};
use crate::plugin::clipboard::{ClipboardAccess, ClipboardPlugin, CLIPBOARD_SET};
use crate::plugin::share::{ShareEvent, SharePlugin};
use crate::protocol::Packet;
use crate::store::load_or_create;
use crate::transport::error::Result;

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
    events_rx: Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<NodeEvent>>>,
    share_rx: Mutex<Option<tokio::sync::broadcast::Receiver<ShareEvent>>>,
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

            let config = NodeConfig {
                name: name_str,
                device_type: DeviceType::Phone,
                port: 0,
                accept_first: false,
                use_lan: j_use_lan != JNI_FALSE,
            };

            let clipboard_clone = Arc::clone(&clipboard);
            let share_clone = share.clone();

            let (node, events_rx) = match runtime.block_on(async {
                let builder = Node::builder(config)
                    .plugin(Box::new(ClipboardPlugin::new(clipboard_clone)))
                    .plugin(Box::new(share_clone));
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
                events_rx: Mutex::new(Some(events_rx)),
                share_rx: Mutex::new(Some(share_rx)),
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

        // 1. Check NodeEvent
        if let Ok(mut lock) = state.events_rx.lock() {
            if let Some(rx) = lock.as_mut() {
                if let Ok(event) = rx.try_recv() {
                    let msg = match event {
                        NodeEvent::PeerConnected(peer) => {
                            format!(
                                "CONNECTED|{}|{}|{}",
                                peer.device_id, peer.name, peer.device_type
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
                        NodeEvent::Notice(notice) => {
                            format!("NOTICE|{notice}")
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

        // 2. Check ShareEvent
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
                            format!("SHARE_RECEIVED|{kind}|{name}|{payload}|{size}")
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
                vec![device_id]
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

        let (sender, share_clone) = {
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
            (node.plugin_sender(), state.share.clone())
        };

        let target_path = PathBuf::from(file_path);

        let transfer_res = state._runtime.block_on(async move {
            share_clone
                .send_file(&sender, &device_id, &target_path)
                .await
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

            let (sender, share_clone) = {
                let lock = match state.node.lock() {
                    Ok(l) => l,
                    Err(_) => return Ok(JNI_FALSE),
                };
                let node = match lock.as_ref() {
                    Some(n) => n,
                    None => return Ok(JNI_FALSE),
                };
                (node.plugin_sender(), state.share.clone())
            };

            let is_url = j_is_url != JNI_FALSE;
            let res = if is_url {
                share_clone.send_url(&sender, &device_id, &text)
            } else {
                share_clone.send_text(&sender, &device_id, &text)
            };

            if res.is_ok() {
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
