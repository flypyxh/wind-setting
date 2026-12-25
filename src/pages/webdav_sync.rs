//! 高级 → WebDAV 数据源同步：安装目录 `data/` 级的轻量 WebDAV 同步。
//!
//! 配置直接读写 core 的四层配置 `[webdav_sync]`，与直通命令 `wind_input webdav set`
//! 共用同一份真相源；上传/下载走 `NetTasks` 后台线程，不阻塞设置界面。

use std::cell::RefCell;
use std::rc::Rc;

use wind_config::Config;
use wind_webdav_sync::{
    ConfigPaths, SyncMode, config::set_user_config, run_sync, state::SyncState,
};
use windui::prelude::*;

use crate::state::AppState;
use crate::widgets::{section, setting_row};

pub const SECTION: &str = "WebDAV 数据同步";
pub const ANCHOR: &str = "advanced:webdav_sync";

#[derive(Clone)]
struct WebdavUi {
    server_url: Signal<String>,
    username: Signal<String>,
    password: Signal<String>,
    cloud_dir: Signal<String>,
    auto_enabled: Signal<bool>,
    interval_minutes: Signal<String>,
    upload_allow: Signal<String>,
    upload_deny: Signal<String>,
    download_allow: Signal<String>,
    download_deny: Signal<String>,
    busy: Signal<bool>,
    status: Signal<String>,
}

fn list_str(v: &[String]) -> String {
    v.join(",")
}

impl WebdavUi {
    fn new() -> Self {
        let ui = Self {
            server_url: signal(String::new()),
            username: signal(String::new()),
            password: signal(String::new()),
            cloud_dir: signal(String::new()),
            auto_enabled: signal(false),
            interval_minutes: signal(String::new()),
            upload_allow: signal(String::new()),
            upload_deny: signal(String::new()),
            download_allow: signal(String::new()),
            download_deny: signal(String::new()),
            busy: signal(false),
            status: signal(String::new()),
        };
        ui.seed();
        ui
    }

    /// 从 core 四层配置读入当前生效值。
    fn seed(&self) {
        let Ok(cfg) = Config::load(Config::data_dir().as_deref()) else {
            self.status.set("读取配置失败，请确认输入法已安装".into());
            return;
        };
        let c = &cfg.webdav_sync;
        self.server_url.set(c.server_url.clone());
        self.username.set(c.username.clone());
        self.password.set(c.password.clone());
        self.cloud_dir.set(c.cloud_dir.clone());
        self.auto_enabled.set(c.auto_enabled);
        self.interval_minutes.set(c.interval_minutes.to_string());
        self.upload_allow.set(list_str(&c.upload_allow));
        self.upload_deny.set(list_str(&c.upload_deny));
        self.download_allow.set(list_str(&c.download_allow));
        self.download_deny.set(list_str(&c.download_deny));
        self.refresh_status();
    }

    fn refresh_status(&self) {
        let info = match ConfigPaths::resolve() {
            Ok(paths) => {
                let state = SyncState::load(&paths.state);
                format!(
                    "本地目录: {}  |  已记账文件: {}",
                    paths.data_dir.display(),
                    state.files.len()
                )
            }
            Err(e) => e,
        };
        self.status.set(info);
    }

    fn save(&self) {
        let pairs = [
            ("server_url", self.server_url.get()),
            ("username", self.username.get()),
            ("password", self.password.get()),
            ("cloud_dir", self.cloud_dir.get()),
            (
                "auto_enabled",
                if self.auto_enabled.get() {
                    "on".into()
                } else {
                    "off".into()
                },
            ),
            ("interval_minutes", self.interval_minutes.get()),
            ("upload_allow", self.upload_allow.get()),
            ("upload_deny", self.upload_deny.get()),
            ("download_allow", self.download_allow.get()),
            ("download_deny", self.download_deny.get()),
        ];
        for (key, value) in pairs {
            if let Err(e) = set_user_config(key, &value) {
                self.status.set(format!("保存失败（{key}）: {e}"));
                return;
            }
        }
        self.refresh_status();
        self.status.set("WebDAV 设置已保存，立即生效".into());
    }
}

fn run_button(ui: &WebdavUi, state: &AppState, label: &str, mode: SyncMode) -> Element {
    let net = state.net.clone();
    let busy = ui.busy;
    let status = ui.status;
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
                status.set("无法确定本地 data 目录".into());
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
                        Some(Ok(report)) => status.set(report.summary()),
                        Some(Err(e)) => status.set(format!("{done_label}失败: {e}")),
                        None => status.set(format!("{done_label}异常中断")),
                    }
                    value.refresh_status();
                },
            );
        })
}

/// 构建高级页的 WebDAV 同步卡片。
pub fn build_section(app: &Rc<RefCell<AppState>>, state: &AppState) -> Element {
    let _ = app;
    let ui = WebdavUi::new();

    let u = ui.clone();
    let status_row = setting_row(
        "同步状态",
        None,
        Element::row()
            .cross(Align::Center)
            .spacing(6)
            .child(Element::label_signal(ui.status).weight(1.0))
            .child(
                Element::button("刷新")
                    .small()
                    .outline_soft()
                    .on_click(move |_| u.refresh_status()),
            ),
    );

    let row = |label: &str, input: Element| setting_row(label, None, input.weight(1.0));
    let sv = ui.server_url;
    let un = ui.username;
    let pw = ui.password;
    let cd = ui.cloud_dir;
    let ae = ui.auto_enabled;
    let im = ui.interval_minutes;
    let ua = ui.upload_allow;
    let ud = ui.upload_deny;
    let da = ui.download_allow;
    let dd = ui.download_deny;

    let save_ui = ui.clone();
    let buttons = Element::row()
        .width_match()
        .spacing(8)
        .child(
            Element::button("保存设置")
                .small()
                .on_click(move |_| save_ui.save()),
        )
        .child(run_button(&ui, state, "手动上传", SyncMode::Upload))
        .child(run_button(&ui, state, "手动下载", SyncMode::Download));

    section(
        SECTION,
        vec![
            status_row,
            row(
                "服务器地址",
                Element::text_input(sv, "https://dav.jianguoyun.com/dav/"),
            ),
            row("云端文件夹", Element::text_input(cd, "FlyPY-Data")),
            row("账号", Element::text_input(un, "注册邮箱")),
            row(
                "第三方应用密码",
                Element::text_input(pw, "坚果云应用密码（非登录密码）"),
            ),
            setting_row(
                "定时自动同步",
                Some("按状态表时间新覆盖旧，不传播删除；间隔单位为分钟（1–1440）"),
                Element::row()
                    .cross(Align::Center)
                    .spacing(8)
                    .child(Element::switch(ae))
                    .child(Element::text_input(im, "30").width(70)),
            ),
            row(
                "上传白名单",
                Element::text_input(ua, "留空=全部；例 schemas/**,config.toml"),
            ),
            row(
                "上传黑名单",
                Element::text_input(ud, "黑名单优先；例 *.tmp"),
            ),
            row(
                "下载白名单",
                Element::text_input(da, "留空=全部；例 schemas/**"),
            ),
            row(
                "下载黑名单",
                Element::text_input(dd, "黑名单优先；例 config.toml,*.tmp"),
            ),
            buttons,
        ],
    )
}
