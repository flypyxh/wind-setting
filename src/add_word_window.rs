//! 快捷加词小窗 — 无标题栏独立窗口，自包含表单**直接渲染**（不用 `Element::dialog`
//! 模态遮罩，避免灰底遮罩套在独立窗里）。
//!
//! 关窗靠按钮 `on_click` 内 `ctx.request_close()`：wind-ui-rust 的
//! `core.rs::call_on_update` 会**丢弃** `on_update` 产生的 `EventOutcome`，故不能靠
//! 响应式哨兵在 `on_update` 里 `request_close`（那样永不生效）；而事件派发路径的
//! `out.close` 是被采纳的（同 `shell.rs` 的「保存并退出」）。
//!
//! 入库直接以 core 传来的 `schemaId` 调 `dict.add`（core 侧 `web_dict_add` 用
//! `data_schema_id` 归一，拼音族折叠为 "pinyin"），**不依赖**词库页的域/类别状态机——
//! 那套状态机对无表格视图的独立窗是错配（曾导致确定不入库）。
//!
//! 与主设置窗用不同 app_id（`wind_setting_addword{suffix}`），互不劫持单例。
//! 启动只做最小 RPC（schema.list 一次取方案名；出码/入库按需）。

use serde_json::json;
use windui::prelude::*;

use crate::auto_encode::{AutoEncode, auto_encode_node};
use crate::cli::AddWordParams;
use crate::pages::dict::state::input_to_wire;
use crate::state::{SchemaInfo, load_schemas};
use crate::theme_def::theme_for;
use crate::weight::{parse_weight, weight_hint};
use crate::widgets::{ENCODE_BTN_W, clear_text_button, paste_button};

/// 从 schema.list 解析目标方案显示名（仅用于标题，best-effort）。
/// 精确 id 命中取其名；未命中且传入非空（可能是拼音变体 id）→ 取拼音域代表名；
/// 再取不到 → 回退显示原始 schema id。
fn resolve_schema_name(schema_id: &str, schemas: &[SchemaInfo]) -> String {
    let name_of = |s: &SchemaInfo| {
        if s.name.is_empty() {
            s.id.clone()
        } else {
            s.name.clone()
        }
    };
    if let Some(s) = schemas.iter().find(|s| s.id == schema_id) {
        return name_of(s);
    }
    if !schema_id.is_empty()
        && let Some(s) = schemas.iter().find(|s| s.kind == "pinyin")
    {
        return name_of(s);
    }
    schema_id.to_string()
}

/// 标题文案：方案名非空 → 「添加到「<方案名>」词库」；否则退回「添加用户词库」。
fn title_text(schema_name: &str) -> String {
    if schema_name.is_empty() {
        "添加用户词库".to_string()
    } else {
        format!("添加到「{schema_name}」词库")
    }
}

/// 运行加词小窗；不返回（App::run 进入消息循环，关窗即退进程）。
pub fn run(params: AddWordParams) {
    let dark = std::env::args().any(|a| a == "--dark");
    // 缺参补齐必须在算标题与初始编码**之前**：两者都吃 schema，补晚了标题显示不出方案名、
    // 初始出码也会拿着空方案去问 core。
    let params = resolve_params(&params);

    // 字段信号（Signal 为 Copy，可直接进多个闭包）。
    let title = signal(title_text(&resolve_schema_name(
        &params.schema,
        &load_schemas(),
    )));
    let schema_id = signal(params.schema.clone());
    let code = signal(initial_code(&params));
    let text = signal(params.text.clone());
    let weight = signal(DEFAULT_WEIGHT.to_string());
    let error = signal(String::new());
    let auto = AutoEncode::new();

    let root = build_form(title, schema_id, code, text, weight, error, auto);

    let app_id = crate::single_instance_app_id(true);
    App::new("添加用户词库", 400, 360)
        // 二次启动：重新解析参数并重填字段（复用同一小窗，不新起进程）。
        .single_instance(app_id, move |argv| {
            if let Some(p) = crate::cli::parse_add_word(&argv) {
                // 二次启动同样可能是裸 `--add-word`（用户从开始菜单再点一次），补齐口径
                // 与首次开窗一致。
                let p = resolve_params(&p);
                title.set(title_text(&resolve_schema_name(&p.schema, &load_schemas())));
                code.set(initial_code(&p));
                schema_id.set(p.schema);
                text.set(p.text);
                error.set(String::new());
                // 预填不是「用户手改编码」：不复位的话第二次深链进来就再也不自动出码了。
                auto.reseed();
            }
        })
        // 键盘提交的**兜底**：焦点落到谁也不接回车的地方（点了窗口空白处而失焦、或停在
        // 「生成编码」这类按钮上）时，Enter / Ctrl+Enter 照样入库。
        //
        // `on_shortcut` 排在焦点控件**之后**（windui `App::on_key`：键先给焦点控件，
        // 它要了就轮不到这里），所以这条兜底既抢不走多行词条框里的换行，也不会替
        // 「取消」按钮做决定——那两处本就该按各自的语义先吃掉这个键。
        .on_shortcut(move |ctx, ev| {
            if ev.key != windui::event::Key::Enter {
                return false;
            }
            if submit(schema_id, code, text, weight, error) {
                ctx.request_close();
            }
            true
        })
        .frameless()
        .centered()
        .theme(theme_for(dark))
        .bg(theme_for(dark).palette.bg)
        .screenshot_from_args()
        .content(root)
        .run();
}

/// 向 core 取加词界面的默认上下文。
///
/// 取不到一律回空（core 没起来、或旧版本没有这个方法）——窗口照常打开，只是没有默认值，
/// 与本次改动前的行为相同。**不弹错**：用户可能就是想手填。
#[derive(Default)]
struct AddWordContext {
    schema: String,
    recent: String,
}

fn add_word_context() -> AddWordContext {
    let Ok(v) = crate::rpc::call_core("dict.addWordContext", &json!({})) else {
        return AddWordContext::default();
    };
    let s = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string()
    };
    AddWordContext {
        schema: s("schemaId"),
        recent: s("recentText"),
    }
}

/// 缺参时该用哪个来源——**纯决策**，调用方只传 core 的上下文。
///
/// 单独成函数是为了可测：`resolve_params` 要发 RPC，测不了；而「哪个参数缺了用谁补」
/// 正是本次要守住的东西。
///
/// 口径：**带了参数就原样用**（深链的意图已经明确，不该被默认值盖掉）；没带才补——方案
/// 取 core 的加词目标方案，词条取最近上屏（与 Ctrl+Shift+= 在 core 侧一致）。没有最近
/// 上屏就留空，不自动读剪贴板；要剪贴板内容由用户在窗口里点「粘贴」。
fn resolve_fields(p: &AddWordParams, ctx: &AddWordContext) -> (String, String) {
    let schema = if p.schema.trim().is_empty() {
        ctx.schema.clone()
    } else {
        p.schema.clone()
    };
    let text = if !p.text.trim().is_empty() {
        // 深链带来的词条不截断：core 那边已经按同一个上限取好了，再截一次只会掩盖分叉。
        p.text.clone()
    } else if !ctx.recent.trim().is_empty() {
        // 最近上屏由 core 按上限取好，原样用。
        ctx.recent.clone()
    } else {
        // 没有最近上屏就留空；剪贴板由窗口里的「粘贴」按钮手动取。
        String::new()
    };
    (schema, text)
}

/// 把 CLI 参数补成**能用**的一套字段。
///
/// `wind-setting --add-word` 这条裸入口不经输入法热键，schema 与 text 都是空的：方案为空
/// 则 `dict.encode` 与 `dict.add` 都会失败，窗口看着正常却什么也做不了。这里按
/// [`resolve_fields`] 的口径补齐。
///
/// 只有缺参时才发一次 RPC 问 core 要上下文；参数齐全时一次 RPC 都不发。
fn resolve_params(p: &AddWordParams) -> AddWordParams {
    let need_schema = p.schema.trim().is_empty();
    let need_text = p.text.trim().is_empty();
    if !need_schema && !need_text {
        return p.clone();
    }
    let ctx = add_word_context();
    let (schema, text) = resolve_fields(p, &ctx);
    AddWordParams {
        text,
        code: p.code.clone(),
        schema,
    }
}

/// 开窗时编码框的初值：core 给了码就用它；只给词条没给码时**当场出一次**。
///
/// 自动出码那个叶子以构建时的版本为基线（构建帧刻意不触发），故这一步不能指望它——
/// 少了这一步，从输入法带着词进来看到的就是「词条填好了、编码空着」，用户还得先点一下
/// 「生成编码」，「自动计算编码」这件事在最常见的入口上恰好不生效。
///
/// 出不了码就留空（同「出不了码不清空」的口径），此后照常可手填或点按钮。
fn initial_code(p: &AddWordParams) -> String {
    if !p.code.trim().is_empty() || p.text.trim().is_empty() {
        return p.code.clone();
    }
    encode_text(&p.schema, &p.text)
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// 标签 + 输入行（左标签定宽，右输入撑满）。
fn field(label: &str, input: Element) -> Element {
    Element::row()
        .width_match()
        .cross(Align::Center)
        .spacing(8)
        .child(
            Element::label(label)
                .font_size(12.5)
                .fg_role(Role::TextMuted)
                .width(40),
        )
        .child(input)
}

/// 按方案反查编码。`Ok(None)` = 出不了码（core 回空码，典型是纯符号），
/// 调用方据此**保持原编码不动**——用户可能已手填了一个能用的码，被一个符号抹掉是净损失。
fn encode_text(schema_id: &str, text: &str) -> Result<Option<String>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    // 词条框是原文，core 收的是转义形态，见 `input_to_wire`。
    let t = input_to_wire(t);
    let v = crate::rpc::call_core("dict.encode", &json!({ "schemaId": schema_id, "text": t }))?;
    let c = v.as_str().unwrap_or_default().trim().to_string();
    Ok(if c.is_empty() { None } else { Some(c) })
}

/// 入库。返回 `true` = 已写库（调用方据此关窗）；`false` = 没写成，文案已写进 `error`。
///
/// 单独成函数而不是留在「确定」的 `on_click` 里，是因为提交有**三个**触发点：鼠标点
/// 「确定」、输入框里回车（`on_submit`）、窗口级快捷键（`on_shortcut`）。前两者拿的是
/// `EventCtx`，第三个拿的是 `ShortcutCtx`——两个类型不通用，逻辑不抽出来第三条路就复用
/// 不了它，只能抄一份，而抄的那份迟早与这份分叉。
fn submit(
    schema_id: Signal<String>,
    code: Signal<String>,
    text: Signal<String>,
    weight: Signal<String>,
    error: Signal<String>,
) -> bool {
    // 原文 → 转义形态再发 core（同词库页 `save_calls`）。
    let t = input_to_wire(text.get().trim());
    let c = code.get().trim().to_string();
    if t.is_empty() {
        error.set("词条不能为空".to_string());
        return false;
    }
    if c.is_empty() {
        error.set("编码不能为空（可点「生成编码」）".to_string());
        return false;
    }
    let w = match parse_weight(&weight.get()) {
        Ok(w) => w,
        Err(e) => {
            error.set(e);
            return false;
        }
    };
    let sid = schema_id.get();
    let p = json!({ "schemaId": sid, "code": c, "text": t, "weight": w });
    match crate::rpc::call_core("dict.add", &p) {
        Ok(_) => true,
        Err(e) => {
            error.set(format!("添加失败：{e}"));
            false
        }
    }
}

/// 窗口预填的权重。
const DEFAULT_WEIGHT: i32 = 1200;

/// 构建整窗表单：标题栏（可拖动 + 关闭）· 编码/生成编码 · 多行词条/粘贴/清空 · 权重 ·
/// 错误提示 · 取消/确定，外加一个不可见的自动出码叶子。
///
/// ## 键盘出口（与输入法里的 `Ctrl+=` 快捷加词对齐）
///
/// 「确定」声明了 [`Element::autofocus`]：开窗即持焦点，故**开窗直接回车就入库**——
/// 从 `Ctrl+Shift+=` 进来时字段已经预填好，这正是最常走的一步。窗口是非模态的
/// （见本文件头），autofocus 才有效；模态对话框里焦点由框架强制交给焦点环首项，
/// 那条路见 `pages::dict::dialogs`。
///
/// 焦点被挪走之后还有两层：单行框的回车、多行词条框的 `Ctrl+Enter` 都经 `on_submit`
/// 提交；焦点落到谁也不接的地方时由 `run()` 里的 `on_shortcut` 兜住。
fn build_form(
    title: Signal<String>,
    schema_id: Signal<String>,
    code: Signal<String>,
    text: Signal<String>,
    weight: Signal<String>,
    error: Signal<String>,
    auto: AutoEncode,
) -> Element {
    // 标题栏：可拖动区 + 标题 + 关闭按钮（window_button::Close 内置 request_close）。
    // 关闭键全包式（同 `shell::build_titlebar`）：`Stretch` 让它吃满标题栏高度，
    // 内边距只挂在标题那一格上，关闭键贴死窗口右缘。
    let titlebar = Element::row()
        .width_match()
        .height(40)
        .cross(Align::Stretch)
        .bg_role(Role::SurfaceAlt)
        .window_drag()
        .child(
            Element::row()
                .weight(1.0)
                .cross(Align::Center)
                .padding_xy(14, 0)
                .child(
                    Element::label_signal(title)
                        .font_size(13.5)
                        .font_weight(600)
                        .fg_role(Role::Text)
                        .weight(1.0)
                        .max_lines(1),
                ),
        )
        .child(Element::window_button(WindowButtonKind::Close).fg_role(Role::Text));

    // 编码行：输入 + 「生成编码」按钮（dict.encode，core 按方案判拼音/五笔）。
    // 平时编码由词条自动生成（见下面的 auto 叶子），这个按钮是**手改编码之后的回头路**：
    // 点它即重新按词条生成，并复位「用户手改」标记恢复自动。
    let code_input = Element::row()
        .weight(1.0)
        .cross(Align::Center)
        .spacing(8)
        // 单行框的回车只有 `on_submit` 这一个出口——按键分发不冒泡，挂在外层容器上
        // 的写法编译得过但永远不触发（windui `inputs.rs` 的注释里钉着这条）。
        .child(
            Element::text_input(code, "")
                .weight(1.0)
                .on_submit(move |ctx| {
                    if submit(schema_id, code, text, weight, error) {
                        ctx.request_close();
                    }
                }),
        )
        .child(
            Element::button("生成编码")
                .small()
                .outline_soft()
                .min_width(ENCODE_BTN_W)
                .on_click(move |_| {
                    let t = text.get();
                    if t.trim().is_empty() {
                        error.set("请先填写词条".to_string());
                        return;
                    }
                    match encode_text(&schema_id.get(), &t) {
                        Ok(Some(c)) => {
                            code.set(c);
                            // 先写码再复位：这次写回不算用户手改，且恢复自动生成。
                            auto.reseed();
                            error.set(String::new());
                        }
                        Ok(None) => error.set("无法为该词条生成编码，已保留原编码".to_string()),
                        Err(e) => error.set(format!("生成编码失败：{e}")),
                    }
                }),
        );

    // 词条行：多行输入 + 粘贴 + 清空。与词库页加/改词对话框同款（同样的 88 高多行框、
    // 同样的尾部按钮），两处界面做同一件事，不该一个单行一个多行。
    // 顶对齐而非居中：正文框有 88 高，小按钮吊在正中间会离标签很远。
    // 没有「最近」按钮：默认词条就是最近上屏，要取剪贴板点「粘贴」，两个来源不重复。
    let text_input = Element::row()
        .weight(1.0)
        .cross(Align::Start)
        .spacing(8)
        .child(
            Element::text_input(text, "")
                .multiline()
                .wrap(true)
                .height(88)
                .weight(1.0)
                // 多行框里裸 Enter 是换行（词条本就允许多行），**Ctrl+Enter** 才是提交
                // ——这条臂由 windui 让出来给应用，正是为了「多行表单怎么用键盘交卷」。
                .on_submit(move |ctx| {
                    if submit(schema_id, code, text, weight, error) {
                        ctx.request_close();
                    }
                }),
        )
        // 两个按钮竖排：词条框有 88 高，正好容得下，且输入框宽度不必再让出一截。
        //
        // 宽度显式取 `ENCODE_BTN_W` 与上一行的「生成编码」对齐——两行的右边缘要齐平。
        .child(
            Element::col()
                .spacing(6)
                .child(paste_button(text, false).width(ENCODE_BTN_W))
                .child(clear_text_button(text).width(ENCODE_BTN_W)),
        );

    // 自动出码：词条一变即按当前方案反查编码；用户手改过编码后让位（见 `auto_encode`）。
    // 小窗里没有「当前类别」这一维，恒生效。
    let auto_node = auto_encode_node(
        auto,
        text,
        code,
        || true,
        move |t| encode_text(&schema_id.get(), t).ok().flatten(),
    );

    let body = Element::col()
        .width_match()
        .padding_xy(16, 12)
        .spacing(10)
        .child(field("编码", code_input))
        .child(field("词条", text_input))
        .child(field(
            "权重",
            Element::row()
                .weight(1.0)
                .cross(Align::Center)
                .spacing(8)
                .child(
                    Element::text_input(weight, "")
                        .width(90)
                        .on_submit(move |ctx| {
                            if submit(schema_id, code, text, weight, error) {
                                ctx.request_close();
                            }
                        }),
                )
                .child(
                    Element::label(weight_hint(DEFAULT_WEIGHT))
                        .font_size(12.0)
                        .fg_role(Role::TextMuted)
                        .weight(1.0)
                        .max_lines(2),
                ),
        ))
        // 错误提示（红字，仅在有错时显示；替代会被 on_update 丢弃的 toast）。
        .child(
            Element::label_signal(error)
                .font_size(12.0)
                // 错误文字走语义色而非硬编码红：随主题解析，与各处 danger 按钮同源。
                .fg_role(Role::Danger)
                .width_match()
                .max_lines(2)
                .visible_when(move || !error.get().is_empty()),
        );

    // 底栏：键盘提示 · 取消（关窗）· 确定（dict.add 成功即关窗，失败显示错误保持打开）。
    let footer = Element::row()
        .width_match()
        .cross(Align::Center)
        .padding_xy(16, 12)
        .spacing(8)
        // 键盘出口的**唯一**可见交代：确定键持有焦点但焦点环不点亮（见那里的注释），
        // 不写出来的话「回车能直接加词」这件事用户只能靠试。占位符本就要有个 weight(1.0)
        // 把两个按钮推到右边，这行字顺带把位置占了，不多花版面。
        .child(
            Element::label("Enter 确定 · Esc 取消")
                .font_size(11.0)
                .fg_role(Role::TextMuted)
                .max_lines(1)
                .weight(1.0),
        )
        .child(
            Element::button("取消")
                .small()
                .outline_soft()
                .on_click(|ctx| ctx.request_close()),
        )
        .child(
            Element::button("确定")
                // 开窗即持焦点 ⇒ 不碰鼠标直接回车就入库（按钮自带裸 Enter / 空格激活）。
                // 焦点环**不点亮**（`honor_autofocus` 里那条 `:focus-visible` 判据：
                // 程序性移交不画焦点框），故这件事在界面上看不出来——底栏那行
                // 「Enter 确定 · Esc 取消」是它唯一的可见交代，别当装饰删掉。
                .autofocus()
                .small()
                .on_click(move |ctx| {
                    if submit(schema_id, code, text, weight, error) {
                        ctx.request_close();
                    }
                }),
        );

    Element::col()
        .fill()
        .bg_role(Role::Surface)
        .child(titlebar)
        .child(Element::divider())
        .child(body)
        // 0×0 不可见叶子，col 无 spacing 故不占位。
        .child(auto_node)
        .child(Element::leaf().weight(1.0))
        .child(Element::divider())
        .child(footer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(text: &str, schema: &str) -> AddWordParams {
        AddWordParams {
            text: text.to_string(),
            code: String::new(),
            schema: schema.to_string(),
        }
    }

    /// core 交代的上下文。
    fn ctx(schema: &str, recent: &str) -> AddWordContext {
        AddWordContext {
            schema: schema.to_string(),
            recent: recent.to_string(),
        }
    }

    /// 深链带来的词条原样用：带参数就是用户意图，不被默认值盖掉。
    #[test]
    fn explicit_params_win_over_defaults() {
        let (s, t) = resolve_fields(&params("你好", "wubi"), &ctx("pinyin", "最近输入"));
        assert_eq!((s.as_str(), t.as_str()), ("wubi", "你好"));
    }

    /// 裸 `--add-word`：方案取 core 的加词目标方案，词条取最近上屏。
    #[test]
    fn bare_launch_takes_current_schema_and_recent() {
        let (s, t) = resolve_fields(&params("", ""), &ctx("wubi", "最近输入"));
        assert_eq!((s.as_str(), t.as_str()), ("wubi", "最近输入"));
    }

    /// 没有最近上屏就留空——不自动读剪贴板，要剪贴板内容由用户点「粘贴」。
    #[test]
    fn blank_recent_leaves_text_empty() {
        for recent in ["", "   ", "\n\t "] {
            let (_, t) = resolve_fields(&params("", ""), &ctx("wubi", recent));
            assert_eq!(t, "", "最近上屏为 {recent:?} 时词条应留空");
        }
    }

    /// 两个来源都空（其实只剩一个）→ 词条留空，窗口照常打开（只是要手填）。
    #[test]
    fn empty_sources_leave_text_blank() {
        let (s, t) = resolve_fields(&params("", ""), &ctx("wubi", ""));
        assert_eq!((s.as_str(), t.as_str()), ("wubi", ""));
    }

    /// 只缺其中一个：另一个不受影响。
    #[test]
    fn only_the_missing_field_is_filled() {
        // 带了词条、没带方案
        let (s, t) = resolve_fields(&params("你好", ""), &ctx("wubi", "最近"));
        assert_eq!((s.as_str(), t.as_str()), ("wubi", "你好"));
        // 带了方案、没带词条
        let (s, t) = resolve_fields(&params("", "pinyin"), &ctx("wubi", "最近"));
        assert_eq!((s.as_str(), t.as_str()), ("pinyin", "最近"));
    }

    /// 全空白的参数等同于没带（`--text=" "` 这种）。
    #[test]
    fn blank_params_count_as_missing() {
        let (s, t) = resolve_fields(&params("  ", "  "), &ctx("wubi", "最近"));
        assert_eq!((s.as_str(), t.as_str()), ("wubi", "最近"));
    }

    /// 深链带来的词条不截断：core 那边已按同一个上限取好，再截一次只会掩盖分叉。
    #[test]
    fn explicit_text_is_never_truncated() {
        let long = "量子纠缠态的测量与坍缩过程";
        let (_, t) = resolve_fields(&params(long, "wubi"), &ctx("wubi", "最近"));
        assert_eq!(t, long);
    }
}
