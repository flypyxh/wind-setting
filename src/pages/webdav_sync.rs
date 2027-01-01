//! 同步 → WebDAV 数据源同步：安装目录 `data/` 级的轻量 WebDAV 同步。
//!
//! 配置直接读写 core 的四层配置 `[webdav_sync]`，与直通命令 `wind_input webdav set`
//! 共用同一份真相源；上传/下载/联通测试走 `NetTasks` 后台线程，不阻塞设置界面。

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::Value;
use wind_config::Config;
use wind_webdav_sync::{
    ConfigPaths, SyncMode,
    client::{agent, ensure_remote_dirs, propfind},
    config::set_user_config,
    run_sync,
    state::SyncState,
};
use windui::prelude::*;

use crate::state::AppState;
use crate::widgets::{section, section_with_attachment, setting_row};

pub const SECTION: &str = "WebDAV 数据同步";
pub const ANCHOR: &str = "sync:webdav_sync";

#[cfg(windows)]
const DIYDATA_PLACEHOLDER: &str = "D:\\IME\\userfiles";
#[cfg(not(windows))]
const DIYDATA_PLACEHOLDER: &str = "/path/to/your/folder";

#[derive(Clone)]
struct WebdavUi {
    app: Rc<RefCell<AppState>>,
    server_url: Signal<String>,
    username: Signal<String>,
    password: Signal<String>,
    cloud_dir: Signal<String>,
    local_dir: Signal<String>,
    userdata_dir: Signal<String>,
    userdata_enabled: Signal<bool>,
    diydata_dir: Signal<String>,
    diydata_enabled: Signal<bool>,
    cloud_usage: Signal<String>,
    auto_enabled: Signal<bool>,
    interval_minutes: Signal<String>,
    upload_allow: Signal<String>,
    upload_deny: Signal<String>,
    download_allow: Signal<String>,
    download_deny: Signal<String>,
    busy: Signal<bool>,
    connected_key: Signal<Option<(String, String, String, String)>>,
    status: Signal<String>,
    notice: Signal<String>,
    last_sync: Signal<String>,
    sync_mode: Signal<String>,
}

fn list_str(v: &[String]) -> String {
    v.join(",")
}

impl WebdavUi {
    fn new(app: Rc<RefCell<AppState>>) -> Self {
        let ui = Self {
            app,
            server_url: signal(String::new()),
            username: signal(String::new()),
            password: signal(String::new()),
            cloud_dir: signal(String::new()),
            local_dir: signal(String::new()),
            userdata_dir: signal(String::new()),
            userdata_enabled: signal(false),
            diydata_dir: signal(String::new()),
            diydata_enabled: signal(false),
            cloud_usage: signal("未统计".into()),
            auto_enabled: signal(false),
            interval_minutes: signal(String::new()),
            upload_allow: signal(String::new()),
            upload_deny: signal(String::new()),
            download_allow: signal(String::new()),
            download_deny: signal(String::new()),
            busy: signal(false),
            connected_key: signal(None),
            status: signal(String::new()),
            notice: signal(String::new()),
            last_sync: signal(String::new()),
            sync_mode: signal(String::new()),
        };
        ui.seed();
        ui
    }

    /// 从 core 四层配置读入当前生效值。
    fn seed(&self) {
        self.refresh();
    }

    /// 重读 `[webdav_sync]` 配置并刷新状态。
    fn refresh(&self) {
        let Ok(cfg) = Config::load(Config::data_dir().as_deref()) else {
            self.status.set("读取配置失败，请确认输入法已安装".into());
            return;
        };
        let c = &cfg.webdav_sync;
        self.server_url.set(c.server_url.clone());
        self.username.set(c.username.clone());
        self.password.set(c.password.clone());
        self.cloud_dir.set(c.cloud_dir.clone());
        self.userdata_enabled
            .set(c.sync_roots.iter().any(|r| r == "userdata"));
        self.diydata_dir.set(c.diydata_dir.clone());
        self.diydata_enabled
            .set(c.sync_roots.iter().any(|r| r == "diydata"));
        self.auto_enabled.set(c.auto_enabled);
        self.interval_minutes.set(c.interval_minutes.to_string());
        self.upload_allow.set(list_str(&c.upload_allow));
        self.upload_deny.set(list_str(&c.upload_deny));
        self.download_allow.set(list_str(&c.download_allow));
        self.download_deny.set(list_str(&c.download_deny));
        self.refresh_status();
    }

    /// 刷新同步状态、上次同步时间与本地目录（只读展示）。
    fn refresh_status(&self) {
        match ConfigPaths::resolve() {
            Ok(paths) => {
                let state = SyncState::load(&paths.state);
                self.local_dir.set(paths.data_dir.display().to_string());
                self.userdata_dir
                    .set(paths.userdata_dir.display().to_string());
                let auto_on = self.auto_enabled.get();
                self.status.set(if auto_on {
                    format!("空闲，已同步文件 {}", state.files.len())
                } else {
                    "未启用".into()
                });
                // 开关开通的是「定时」这一项；手动上传/下载始终可用，与开关无关。
                self.sync_mode.set(if auto_on {
                    "定时 / 手动".into()
                } else {
                    "手动".into()
                });
                self.last_sync.set(
                    std::fs::metadata(&paths.state)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .and_then(|d| chrono::DateTime::from_timestamp(d.as_secs() as i64, 0))
                        .map(|dt| {
                            dt.with_timezone(&chrono::Local)
                                .format("%Y-%m-%d %H:%M:%S")
                                .to_string()
                        })
                        .unwrap_or_else(|| "尚未同步".into()),
                );
            }
            Err(e) => {
                self.local_dir.set("未知".into());
                self.userdata_dir.set("未知".into());
                self.status.set(e);
                self.last_sync.set("尚未同步".into());
                self.sync_mode.set("手动".into());
            }
        }
    }

    /// 保存连接四项（测试联通前先落盘，保证测的是界面当前输入）。
    fn save_connection(&self) -> Result<(), String> {
        for (key, value) in [
            ("server_url", self.server_url.get()),
            ("username", self.username.get()),
            ("password", self.password.get()),
            ("cloud_dir", self.cloud_dir.get()),
        ] {
            set_user_config(key, &value).map_err(|e| format!("保存失败（{key}）: {e}"))?;
        }
        sync_baseline(
            &self.app,
            &["server_url", "username", "password", "cloud_dir"],
        );
        Ok(())
    }

    /// 只清账号与密码，不动服务器地址、云端目录与黑白名单。
    fn clear_credentials(&self) {
        for key in ["username", "password"] {
            if let Err(e) = set_user_config(key, "") {
                self.notice.set(format!("清空失败（{key}）: {e}"));
                return;
            }
        }
        sync_baseline(&self.app, &["username", "password"]);
        self.username.set(String::new());
        self.password.set(String::new());
        self.connected_key.set(None);
        self.notice.set("已清空账号与密码".into());
    }

    /// 四项连接参数与最近一次测试成功时一致，才显示「已联通」。
    fn is_connected(&self) -> bool {
        self.connected_key
            .get()
            .as_ref()
            .is_some_and(|(url, user, pass, dir)| {
                *url == self.server_url.get()
                    && *user == self.username.get()
                    && *pass == self.password.get()
                    && *dir == self.cloud_dir.get()
            })
    }
}

/// 与 core `webdav set` 共用的取值校验与归一化。非法输入返回 `None`，
/// 写回器跳过该项，不把非法值送进 `config.setItems`。
fn field_value(key: &str, raw: &str) -> Option<Value> {
    wind_config::webdav_sync::parse_set_value(key, raw)
        .ok()
        .and_then(|v| serde_json::to_value(v).ok())
}

/// 即时落盘按钮（测试联通 / 清空账号密码）绕过全局 `AppState::save`，
/// 写盘后同步 diff 基线，避免状态点误判「未保存」或下次保存重复写这批键。
fn sync_baseline(app: &Rc<RefCell<AppState>>, keys: &[&str]) {
    let Ok(cfg) = Config::load(Config::data_dir().as_deref()) else {
        return;
    };
    let Ok(Value::Object(mut root)) = serde_json::to_value(cfg) else {
        return;
    };
    let Some(Value::Object(sec)) = root.remove("webdav_sync") else {
        return;
    };
    let Ok(mut st) = app.try_borrow_mut() else {
        return;
    };
    for key in keys {
        if let Some(v) = sec.get(*key) {
            let path = format!("webdav_sync.{key}");
            st.base_config.set_path(&path, v.clone());
            st.current_config.set_path(&path, v.clone());
        }
    }
}

/// 把本页 11 项登记进全局 FieldRegistry：writers 交给底栏「应用」「确定」统一落盘，
/// loaders 供「重载」与数据到达时回填 Signal，与 core `config_schema.rs` 的键一一对应。
fn register_fields(ui: &WebdavUi, app: &Rc<RefCell<AppState>>) {
    let fields = app.borrow().fields.clone();
    let str_pairs: [(&str, Signal<String>); 5] = [
        ("server_url", ui.server_url),
        ("username", ui.username),
        ("password", ui.password),
        ("cloud_dir", ui.cloud_dir),
        ("diydata_dir", ui.diydata_dir),
    ];
    let list_pairs: [(&str, Signal<String>); 4] = [
        ("upload_allow", ui.upload_allow),
        ("upload_deny", ui.upload_deny),
        ("download_allow", ui.download_allow),
        ("download_deny", ui.download_deny),
    ];
    {
        let mut writers = fields.writers.borrow_mut();
        for (key, sig) in str_pairs {
            writers.push(Box::new(move |cfg| {
                if let Some(v) = field_value(key, &sig.get()) {
                    cfg.set_path(&format!("webdav_sync.{key}"), v);
                }
            }));
        }
        for (key, sig) in list_pairs {
            writers.push(Box::new(move |cfg| {
                if let Some(v) = field_value(key, &sig.get()) {
                    cfg.set_path(&format!("webdav_sync.{key}"), v);
                }
            }));
        }
        let ud = ui.userdata_enabled;
        let dd = ui.diydata_enabled;
        writers.push(Box::new(move |cfg| {
            let mut roots = vec!["data".to_string()];
            if ud.get() {
                roots.push("userdata".to_string());
            }
            if dd.get() {
                roots.push("diydata".to_string());
            }
            cfg.set_path(
                "webdav_sync.sync_roots",
                Value::Array(roots.into_iter().map(Value::String).collect()),
            );
        }));
        let sig = ui.auto_enabled;
        writers.push(Box::new(move |cfg| {
            cfg.set_path("webdav_sync.auto_enabled", Value::Bool(sig.get()));
        }));
        let sig = ui.interval_minutes;
        writers.push(Box::new(move |cfg| {
            if let Some(v) = field_value("interval_minutes", &sig.get()) {
                cfg.set_path("webdav_sync.interval_minutes", v);
            }
        }));
    }
    {
        let mut loaders = fields.loaders.borrow_mut();
        for (key, sig) in str_pairs {
            let path = format!("webdav_sync.{key}");
            loaders.insert(
                path.clone(),
                Box::new(move |cfg| {
                    if let Some(v) = cfg.get_str(&path) {
                        sig.set(v.to_string());
                    }
                }),
            );
        }
        for (key, sig) in list_pairs {
            let path = format!("webdav_sync.{key}");
            loaders.insert(
                path.clone(),
                Box::new(move |cfg| {
                    let text = cfg
                        .get_array(&path)
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str())
                                .collect::<Vec<_>>()
                                .join(",")
                        })
                        .unwrap_or_default();
                    sig.set(text);
                }),
            );
        }
        let path = "webdav_sync.sync_roots".to_string();
        let sig = ui.userdata_enabled;
        loaders.insert(
            path.clone(),
            Box::new(move |cfg| {
                let on = cfg
                    .get_array(&path)
                    .map(|a| a.iter().any(|v| v.as_str() == Some("userdata")))
                    .unwrap_or(false);
                sig.set(on);
            }),
        );
        let path = "webdav_sync.auto_enabled".to_string();
        let sig = ui.auto_enabled;
        loaders.insert(
            path.clone(),
            Box::new(move |cfg| {
                if let Some(v) = cfg.get_bool(&path) {
                    sig.set(v);
                }
            }),
        );
        let path = "webdav_sync.interval_minutes".to_string();
        let sig = ui.interval_minutes;
        loaders.insert(
            path.clone(),
            Box::new(move |cfg| {
                if let Some(v) = cfg.get_u64(&path) {
                    sig.set(v.to_string());
                }
            }),
        );
    }
}

/// 把字节数格式化成易读体积。
fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit + 1 < UNITS.len() {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.2} {}", UNITS[unit])
    }
}

/// 统计云端文件夹已用空间；未填凭据时返回「未统计」，不发网络请求。
fn estimate_cloud_usage(paths: &ConfigPaths) -> Result<String, String> {
    let cfg = wind_webdav_sync::load_config(paths)?;
    if cfg.username.trim().is_empty() || cfg.password.is_empty() {
        return Ok("未统计".into());
    }
    let (files, exists) = propfind(&agent(), &cfg)?;
    Ok(if exists {
        format_size(files.values().map(|f| f.size).sum())
    } else {
        "0 B".into()
    })
}

/// 后台检查云端文件夹，不存在则按 `cloud_dir` 设定名 MKCOL 建立；返回 `(目录名, 文件数, 是否新建, 已用字节)`。
fn ensure_cloud_dir(paths: &ConfigPaths) -> Result<(String, usize, bool, u64), String> {
    let cfg = wind_webdav_sync::load_config(paths)?;
    let (files, exists) = propfind(&agent(), &cfg)?;
    if exists {
        let total = files.values().map(|f| f.size).sum();
        Ok((cfg.cloud_dir, files.len(), false, total))
    } else {
        ensure_remote_dirs(&agent(), &cfg, &[])?;
        let (files, _) = propfind(&agent(), &cfg)?;
        let total = files.values().map(|f| f.size).sum();
        Ok((cfg.cloud_dir, files.len(), true, total))
    }
}

/// 「测试联通情况 / 已联通」按钮：连接成功且四项连接参数未改动时显示「已联通」，点击仍可重测。
fn test_connection_button(ui: &WebdavUi, state: &AppState, label: &'static str) -> Element {
    let u = ui.clone();
    let n = state.net.clone();
    let notice = ui.notice;
    let busy = ui.busy;
    Element::button(label)
        .small()
        .outline_soft()
        .enabled_when(move || !busy.get())
        .on_click(move |_| {
            let u = u.clone();
            if let Err(e) = u.save_connection() {
                notice.set(e);
                return;
            }
            let Ok(paths) = ConfigPaths::resolve() else {
                notice.set("无法确定本地 data 目录".into());
                return;
            };
            u.connected_key.set(None);
            u.busy.set(true);
            u.status.set("测试联通中…".into());
            n.spawn(
                move |_| {
                    let (dir, count, created, total) = ensure_cloud_dir(&paths)?;
                    let msg = if created {
                        format!("连接成功：已创建云端文件夹「{dir}」，文件 {count} 个")
                    } else {
                        format!("连接成功：云端文件夹「{dir}」已存在，文件 {count} 个")
                    };
                    Ok::<(String, String), String>((msg, format_size(total)))
                },
                move |result| {
                    u.busy.set(false);
                    match result {
                        Some(Ok((text, usage))) => {
                            u.connected_key.set(Some((
                                u.server_url.get(),
                                u.username.get(),
                                u.password.get(),
                                u.cloud_dir.get(),
                            )));
                            u.notice.set(text);
                            u.cloud_usage.set(usage);
                        }
                        Some(Err(e)) => {
                            u.connected_key.set(None);
                            u.notice.set(format!("连接失败: {e}"));
                        }
                        None => {
                            u.connected_key.set(None);
                            u.notice.set("测试联通异常中断".into());
                        }
                    }
                    u.refresh_status();
                },
            );
        })
}

fn run_button(ui: &WebdavUi, state: &AppState, label: &str, mode: SyncMode) -> Element {
    let net = state.net.clone();
    let busy = ui.busy;
    let status = ui.status;
    let notice = ui.notice;
    let done_ui = ui.clone();
    let paths = ConfigPaths::resolve().ok();
    let button_label = label.to_string();
    let click_label = button_label.clone();
    Element::button(button_label.as_str())
        .small()
        .outline_soft()
        .enabled_when(move || !busy.get())
        .on_click(move |_| {
            let Some(paths) = paths.clone() else {
                notice.set("无法确定本地 data 目录".into());
                return;
            };
            busy.set(true);
            status.set(format!("{click_label}中…"));
            let done_label = click_label.clone();
            let value = done_ui.clone();
            net.spawn(
                move |_| run_sync(mode, &paths),
                move |result| {
                    busy.set(false);
                    match result {
                        Some(Ok(report)) => {
                            status.set("空闲，已是最新".into());
                            notice.set(report.summary());
                        }
                        Some(Err(e)) => notice.set(format!("{done_label}失败: {e}")),
                        None => notice.set(format!("{done_label}异常中断")),
                    }
                    value.refresh_status();
                },
            );
        })
}

/// 构建同步页的 WebDAV 同步卡片（服务器 / 状态 / 黑白名单三张卡）。
pub fn build_section(app: &Rc<RefCell<AppState>>, state: &AppState) -> Element {
    let ui = WebdavUi::new(app.clone());
    let ud_state = ui.userdata_enabled;
    let dd_state = ui.diydata_enabled;
    let data_state = signal(true);
    // 三行目录在路径前加定宽前缀，前缀左对齐；左标签列留空，
    // 让前缀起点与上方输入框左边界一致。
    const DIR_PREFIX_W: i32 = 84;
    let dir_row = |prefix: &str, path: Element, toggle: Element| {
        setting_row(
            "",
            None,
            Element::row()
                .cross(Align::Center)
                .spacing(8)
                .child(Element::label(prefix).width(DIR_PREFIX_W))
                .child(path.weight(1.0))
                .child(toggle),
        )
    };
    register_fields(&ui, app);
    let row = |label: &str, input: Element| setting_row(label, None, input.weight(1.0));

    let conn_ui = ui.clone();
    let conn_ui2 = ui.clone();
    let clear_ui = ui.clone();
    let usage_ui = ui.clone();
    let usage_net = state.net.clone();
    let usage_busy = ui.busy;
    // 用 setting_row 的统一行高，避免底部按钮行比上方设置行窄。
    let server_buttons = setting_row(
        "",
        None,
        Element::row()
            .cross(Align::Center)
            .spacing(8)
            .child(
                test_connection_button(&ui, state, "测试联通情况")
                    .visible_when(move || !conn_ui.is_connected()),
            )
            .child(
                test_connection_button(&ui, state, "已联通")
                    .visible_when(move || conn_ui2.is_connected())
                    .tooltip("点击重新测试联通情况"),
            )
            .child(
                Element::button("清空账号密码")
                    .small()
                    .outline_soft()
                    .on_click(move |_| clear_ui.clear_credentials()),
            ),
    );

    let server_card = section_with_attachment(
        "WebDAV 服务器",
        vec![
            row(
                "服务器地址",
                Element::text_input(ui.server_url, "https://dav.jianguoyun.com/dav/"),
            ),
            row(
                "云端文件夹",
                Element::text_input(ui.cloud_dir, "FlyPY-Data"),
            ),
            row("账号", Element::text_input(ui.username, "注册邮箱")),
            row(
                "密码",
                Element::text_input(ui.password, "坚果云应用密码（非登录密码）")
                    .password()
                    .reveal_toggle(),
            ),
            setting_row(
                "已用空间",
                Some("云端文件夹已占用空间；点「统计」或「测试联通情况」刷新"),
                Element::row()
                    .cross(Align::Center)
                    .spacing(6)
                    .child(Element::label_signal(ui.cloud_usage).weight(1.0))
                    .child(
                        Element::button("统计")
                            .small()
                            .outline_soft()
                            .enabled_when(move || !usage_busy.get())
                            .on_click(move |_| {
                                let u = usage_ui.clone();
                                let n = usage_net.clone();
                                u.busy.set(true);
                                n.spawn(
                                    move |_| {
                                        let Ok(paths) = ConfigPaths::resolve() else {
                                            return Ok::<String, String>("未统计".into());
                                        };
                                        estimate_cloud_usage(&paths)
                                    },
                                    move |result| {
                                        u.busy.set(false);
                                        match result {
                                            Some(Ok(text)) => u.cloud_usage.set(text),
                                            Some(Err(e)) => u.notice.set(format!("统计失败: {e}")),
                                            None => u.notice.set("统计异常中断".into()),
                                        }
                                    },
                                );
                            }),
                    ),
            ),
            dir_row(
                "安装目录：",
                Element::label_signal(ui.local_dir),
                Element::switch(data_state).enabled_when(|| false),
            )
            .tooltip("安装目录下的数据目录，默认同步根，始终启用"),
            dir_row(
                "用户目录：",
                Element::label_signal(ui.userdata_dir),
                Element::switch(ud_state).on_switch_change(move |ctx, on| {
                    ctx.toast(if on {
                        "已启用 userdata 同步，点「应用」或「确定」后生效"
                    } else {
                        "已停用 userdata 同步，点「应用」或「确定」后生效"
                    });
                }),
            )
            .tooltip("用户主题、用户词库等；启用后与 data 并列同步，同样受黑白名单限制"),
            dir_row(
                "自定目录：",
                Element::text_input(ui.diydata_dir, DIYDATA_PLACEHOLDER),
                Element::switch(dd_state).on_switch_change(move |ctx, on| {
                    ctx.toast(if on {
                        "已启用 diydata 同步，点「应用」或「确定」后生效"
                    } else {
                        "已停用 diydata 同步，点「应用」或「确定」后生效"
                    });
                }),
            )
            .tooltip("可修改的本地绝对路径，同步到 cloud_dir/diydata/，受黑白名单限制"),
            server_buttons,
        ],
        {
            let notice_ui = ui.notice;
            let th = windui::theme::current();
            Element::row()
                .width_match()
                .cross(Align::Center)
                .height(th.form.row_height())
                .child(Element::label_signal(notice_ui).weight(1.0))
                .visible_when(move || !notice_ui.get().is_empty())
        },
    );

    let refresh_ui = ui.clone();
    let toggle_ui = ui.clone();
    let ae = ui.auto_enabled;
    let im = ui.interval_minutes;
    let status_card = section(
        "状态",
        vec![
            setting_row(
                "数据同步",
                Some("定时自动同步；拨动后点「应用/确定」生效，手动上传/下载始终可用"),
                Element::switch(ae).on_switch_change(move |ctx, on| {
                    toggle_ui.refresh_status();
                    let need_cred = toggle_ui.username.get().trim().is_empty()
                        || toggle_ui.password.get().is_empty();
                    ctx.toast(if on {
                        if need_cred {
                            "已开通定时同步功能，点「应用」或「确定」后生效；填写账号与密码后才会按间隔执行"
                        } else {
                            "已开通定时同步功能，点「应用」或「确定」后生效"
                        }
                    } else {
                        "已关闭定时同步功能，点「应用」或「确定」后生效"
                    });
                }),
            ),
            setting_row(
                "状态",
                None,
                Element::row()
                    .cross(Align::Center)
                    .spacing(6)
                    .child(Element::label_signal(ui.status).weight(1.0))
                    .child(
                        Element::button("刷新")
                            .small()
                            .outline_soft()
                            .on_click(move |_| refresh_ui.refresh_status()),
                    ),
            ),
            setting_row(
                "上次同步",
                None,
                Element::label_signal(ui.last_sync).weight(1.0),
            ),
            setting_row(
                "同步方式",
                Some("手动上传/下载始终可用；定时由上方开关开通，实时同步尚未实现"),
                Element::label_signal(ui.sync_mode).weight(1.0),
            ),
            setting_row(
                "同步间隔",
                Some("1–1440 分钟"),
                Element::row()
                    .cross(Align::Center)
                    .spacing(6)
                    .child(Element::text_input(im, "30").width(70))
                    .child(Element::label("分钟")),
            )
            .visible_when(move || ae.get()),
        ],
    );

    // 黑白名单四行标签列定宽贴近文字，输入框左移、多留显示空间
    // （setting_row 的左列 weight(1.0) 会把输入框挤到右半边）。
    let list_row = |label: &str, input: Element| {
        let th = windui::theme::current();
        let (f, m) = (&th.form, &th.metrics);
        Element::row()
            .width_match()
            .cross(Align::Center)
            .height(f.row_height())
            .spacing(f.gap(m))
            .child(
                Element::label(label)
                    .font_size(f.label_size(m))
                    .font_weight(f.label_weight())
                    .fg_role(Role::Text)
                    .width(100)
                    .max_lines(1)
                    .truncate(Truncate::End),
            )
            .child(input.weight(1.0))
    };
    let list_card = section(
        "黑白名单",
        vec![
            list_row(
                "上传白名单",
                Element::text_input(ui.upload_allow, "留空=全部；例 schemas/**,config.toml"),
            ),
            list_row(
                "上传黑名单",
                Element::text_input(ui.upload_deny, "黑名单优先；例 *.tmp"),
            ),
            list_row(
                "下载白名单",
                Element::text_input(ui.download_allow, "留空=全部；例 schemas/**"),
            ),
            list_row(
                "下载黑名单",
                Element::text_input(ui.download_deny, "黑名单优先；例 config.toml,*.tmp"),
            ),
        ],
    );

    // 本页 11 项配置已登记进全局 FieldRegistry，由底栏「应用」「确定」统一保存。
    // 上传/下载是动作按钮，放在「状态」与「黑白名单」之间：先看状态再操作，名单收尾。
    let buttons = Element::row()
        .width_match()
        .cross(Align::Center)
        .spacing(8)
        .child(Element::col().weight(1.0))
        .child(run_button(&ui, state, "上传", SyncMode::Upload))
        .child(run_button(&ui, state, "下载", SyncMode::Download));

    Element::col()
        .width_match()
        .spacing(18)
        .child(server_card)
        .child(status_card)
        .child(buttons)
        .child(list_card)
}
