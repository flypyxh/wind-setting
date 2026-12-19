//! 词库管理页 — 统一词条表格框架 + 五类数据（短语/用户词库/临时词库/词频/候选调整）。
//!
//! 分层：
//! - [`spec`]：类别描述（列/操作/RPC/作用域）+ 统一行模型 + json 映射。
//! - （后续）`state`：`DictManagerState` 数据加载/刷新/写操作。
//! - （后续）`view`：两级导航 + 工具栏 + 表格 + 分页。
//! - （后续）`dialogs`：加/改词、确认对话框。

pub mod batch;
pub mod category_nav;
pub mod charset_new;
pub mod dialogs;
pub mod file_edit;
pub mod reactive;
pub mod sidebar;
pub mod spec;
pub mod state;
pub mod stats_dialog;
pub mod sys_cats;
pub mod user_libs;
pub mod view;
pub mod wordlist;

pub use dialogs::build_dict_dialogs;

use std::cell::RefCell;
use std::rc::Rc;
use windui::prelude::*;

use crate::state::AppState;

/// 主窗「词库」页的两栏主体：左栏数据域（无返回按钮、刷新独占底栏）+ 竖分隔线 + 右栏
/// （阶段一的两栏改造：主词库/候选调整头部切换 + 表格）。
///
/// 对话框不在这里挂——词库对话框统一由 `shell::build` 挂到主窗根 stack（全窗模态遮罩 +
/// 居中）。自绘标题栏也不要——主窗已有标题栏。
pub fn build_main_page(app: &Rc<RefCell<AppState>>) -> Element {
    let mgr = app.borrow().dict_mgr.clone();
    let vdivider = || {
        Element::leaf()
            .width(1)
            .height_match()
            .bg_role(Role::Divider)
    };
    let app_menu = app.clone();
    let sidebar = sidebar::build_sidebar(&mgr, None).on_context_menu(move || {
        crate::pages::config_import::import_menu_items_via_main_window(&app_menu)
    });
    Element::row()
        .fill()
        .child(sidebar)
        .child(vdivider())
        .child(view::build_page_for(mgr).weight(1.0))
}
