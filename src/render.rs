// 渲染:当前 session 网格(上方) + 底部 tab 栏(最后一行)。
use std::io::Write;

use anyhow::Result;
use crossterm::{
    cursor, queue,
    style::{Attribute, Color, Print, ResetColor, SetAttribute, SetBackgroundColor, SetForegroundColor},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// tab 栏命中区:各 tab 的列区间 + `+` 新建按钮的列区间(None = 放不下未画)。
type BarHit = (Vec<(u16, u16)>, Option<(u16, u16)>);

use crate::config::Theme;

/// 设置前/背景色;若两者皆 None 且 reverse_if_none,则用反显(保持配置留空=现行 Reverse 的语义)。
fn set_style<W: Write>(out: &mut W, fg: Option<Color>, bg: Option<Color>, reverse_if_none: bool) -> Result<()> {
    if fg.is_none() && bg.is_none() && reverse_if_none {
        queue!(out, SetAttribute(Attribute::Reverse))?;
    } else {
        if let Some(c) = fg {
            queue!(out, SetForegroundColor(c))?;
        }
        if let Some(c) = bg {
            queue!(out, SetBackgroundColor(c))?;
        }
    }
    Ok(())
}

fn reset_style<W: Write>(out: &mut W) -> Result<()> {
    queue!(out, SetAttribute(Attribute::Reset), ResetColor)?;
    Ok(())
}

/// 截断字符串到至多 max 个显示列,不切半个全宽字符。返回 (可打印串, 实际列宽)。
fn truncate_to_width(s: &str, max: u16) -> (String, u16) {
    let max = max as usize;
    let mut w = 0usize;
    let mut out = String::new();
    for ch in s.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if w + cw > max {
            break;
        }
        out.push(ch);
        w += cw;
    }
    (out, w as u16)
}

fn conv(c: vt100::Color) -> Color {
    match c {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::AnsiValue(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb { r, g, b },
    }
}

/// 菜单几何:返回 (top_row, left_col, width)。render 绘制与 main 命中判定共用,保证一致。
/// 宽度按最长项("复制 claude 会话"比"改名"宽)自适应,clamp 到终端宽度。
pub fn menu_layout(bar_row: u16, anchor_col: u16, cols: u16, items: &[String]) -> (u16, u16, u16) {
    let content = items
        .iter()
        .map(|it| UnicodeWidthStr::width(format!(" {it} ").as_str()) as u16)
        .max()
        .unwrap_or(1);
    let w = content.max(1).min(cols.max(1)); // 至少 1,且不超终端宽
    let top = bar_row.saturating_sub(items.len() as u16);
    let col = anchor_col.min(cols.saturating_sub(w)); // 不超右边界
    (top, col, w)
}

fn draw_menu<W: Write>(
    out: &mut W,
    bar_row: u16,
    anchor: u16,
    cols: u16,
    sel: usize,
    theme: &Theme,
    items: &[String],
) -> Result<()> {
    let (top, col, w) = menu_layout(bar_row, anchor, cols, items);
    for (i, item) in items.iter().enumerate() {
        let row = top + i as u16;
        let label = format!(" {item} ");
        let (vis, vw) = truncate_to_width(&label, w);
        let line = format!("{vis}{}", " ".repeat((w - vw) as usize));
        queue!(out, cursor::MoveTo(col, row))?;
        if i == sel {
            set_style(out, theme.menu_sel_fg, theme.menu_sel_bg, true)?;
        } else {
            set_style(out, theme.menu_fg, theme.menu_bg, false)?;
        }
        queue!(out, Print(line))?;
        reset_style(out)?;
    }
    Ok(())
}

/// 居中模态浮层:把若干行画成一个带背景的框(确认/错误用)。键盘驱动,无需返回命中区。
fn draw_modal<W: Write>(
    out: &mut W,
    cols: u16,
    term_rows: u16,
    lines: &[String],
    theme: &Theme,
) -> Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    // 框宽 = 最长行显示宽 + 左右各 1 空格,clamp 到终端宽
    let content = lines
        .iter()
        .map(|l| UnicodeWidthStr::width(l.as_str()) as u16)
        .max()
        .unwrap_or(0);
    let w = (content + 2).max(1).min(cols.max(1));
    let h = lines.len() as u16;
    let top = term_rows.saturating_sub(h) / 2;
    let col = cols.saturating_sub(w) / 2;
    for (i, line) in lines.iter().enumerate() {
        let row = top + i as u16;
        if row >= term_rows {
            break;
        }
        let (vis, vw) = truncate_to_width(&format!(" {line}"), w);
        let pad = " ".repeat((w - vw) as usize);
        queue!(out, cursor::MoveTo(col, row))?;
        set_style(out, theme.menu_fg, theme.menu_bg, false)?;
        queue!(out, Print(format!("{vis}{pad}")))?;
        reset_style(out)?;
    }
    Ok(())
}

/// 内容区单元格快照,用于**帧间差量**:只重写和上一帧不同的 cell,不动没变的格子。
/// 这样高频刷新的 TUI(claude 计时器/spinner)重绘时,不会把终端原生选区(Shift 选择)整片抹掉。
#[derive(Clone, PartialEq)]
enum CellSnap {
    Cont,  // 宽字符的后半(由前半的字形覆盖,不单独重画)
    Blank, // 网格空洞(screen.cell == None)
    Glyph {
        text: String,
        fg: u32,
        bg: u32,
        attrs: u8, // bit0 bold / bit1 dim / bit2 italic / bit3 underline / bit4 inverse
    },
}

/// vt100 颜色编码成可比较的 u32(高字节 = 类型 tag),供帧间快照比对。
fn enc_color(c: vt100::Color) -> u32 {
    match c {
        vt100::Color::Default => 0,
        vt100::Color::Idx(i) => 0x0100_0000 | i as u32,
        vt100::Color::Rgb(r, g, b) => {
            0x0200_0000 | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
        }
    }
}

fn snap_of(cell: Option<&vt100::Cell>) -> CellSnap {
    match cell {
        None => CellSnap::Blank,
        Some(c) if c.is_wide_continuation() => CellSnap::Cont,
        Some(c) => {
            let mut attrs = 0u8;
            if c.bold() {
                attrs |= 1;
            }
            if c.dim() {
                attrs |= 2;
            }
            if c.italic() {
                attrs |= 4;
            }
            if c.underline() {
                attrs |= 8;
            }
            if c.inverse() {
                attrs |= 16;
            }
            CellSnap::Glyph {
                text: c.contents().to_string(),
                fg: enc_color(c.fgcolor()),
                bg: enc_color(c.bgcolor()),
                attrs,
            }
        }
    }
}

/// 在 (col,row) 处重画一个 cell(完整 SGR + 内容)。差量重画的 cell 互不相邻,故每个都独立 Reset+定位。
fn emit_cell<W: Write>(out: &mut W, row: u16, col: u16, cell: Option<&vt100::Cell>) -> Result<()> {
    queue!(out, cursor::MoveTo(col, row), SetAttribute(Attribute::Reset))?;
    match cell {
        Some(c) => {
            queue!(
                out,
                SetForegroundColor(conv(c.fgcolor())),
                SetBackgroundColor(conv(c.bgcolor()))
            )?;
            if c.bold() {
                queue!(out, SetAttribute(Attribute::Bold))?;
            }
            if c.dim() {
                queue!(out, SetAttribute(Attribute::Dim))?; // 灰色占位/ghost 文本(claude 用 SGR 2 faint)
            }
            if c.italic() {
                queue!(out, SetAttribute(Attribute::Italic))?;
            }
            if c.underline() {
                queue!(out, SetAttribute(Attribute::Underlined))?;
            }
            if c.inverse() {
                queue!(out, SetAttribute(Attribute::Reverse))?;
            }
            let contents = c.contents();
            if contents.is_empty() {
                queue!(out, Print(" "))?;
            } else {
                queue!(out, Print(contents))?;
            }
        }
        None => {
            queue!(out, Print(" "))?;
        }
    }
    Ok(())
}

/// 渲染器:持有上一帧的整帧状态,实现**帧间差量**——内容/ tab 栏/光标都没变时这一帧**一个字节都不发**。
/// 关键:终端会在应用往屏幕写入时清掉用户的原生选区(Shift 选择),所以"没变化就不写"才能保住选区。
#[derive(Default)]
pub struct Renderer {
    prev: Vec<CellSnap>, // 内容区(rows 0..bar_row)每个 cell 上一帧的快照
    cols: u16,
    rows: u16,                  // 内容区行数(= bar_row)
    tab_titles: Vec<String>,    // 上一帧 tab 栏的标题(变了才重画 tab 栏)
    tab_active: usize,          // 上一帧 active 索引
    tab_scrolled: bool,         // 上一帧滚动态
    tab_mouse_off: bool,        // 上一帧鼠标上报开关态(影响 [MOUSE OFF] 指示)
    tab_renaming: bool,         // 上一帧是否处于重命名编辑态(影响编辑高亮)
    bar_hit: BarHit,            // 缓存的 tab 命中区(跳过 tab 重画时原样返回)
    prev_cursor: Option<(u16, u16)>, // 上一帧光标位置(None=隐藏);变了才动光标
}

impl Renderer {
    /// 画一帧。返回 tab 栏每个 tab 的列区间 [(start,end)],供鼠标点击命中。
    /// `force_full` = 这帧强制全量重绘(切 tab / 滚动状态变 / 浮层开或刚关 时,差量不可靠,见 main)。
    /// `term_rows` = 真实终端行数,用于在极小终端时不向屏幕外绘制。
    #[allow(clippy::too_many_arguments)]
    pub fn draw<W: Write>(
        &mut self,
        out: &mut W,
        screen: &vt100::Screen,
        cols: u16,
        child_rows: u16,
        term_rows: u16,
        titles: &[String],
        active: usize,
        show_cursor: bool,
        scrolled: bool,
        menu: Option<(u16, usize, &[String])>, // 右键菜单:(锚点列, 选中项, 动态项标签)
        modal: Option<&[String]>,              // 居中模态浮层(确认/错误);键盘驱动,无命中区
        theme: &Theme,
        mouse_off: bool, // 鼠标上报已关(tab 栏显 [MOUSE OFF])
        renaming: bool,  // 正在重命名当前 tab(编辑态高亮 + 光标)
        force_full: bool,
    ) -> Result<BarHit> {
        // tab 栏所在行:正常 = child_rows;真实终端过矮时夹住,不越界
        let bar_row = child_rows.min(term_rows.saturating_sub(1));

        // ── 内容区差量 → 先写进 scratch,不直接落 out(便于"没变化就整帧不发")──
        let content_rows = bar_row;
        let needed = content_rows as usize * cols as usize;
        let do_full =
            force_full || self.cols != cols || self.rows != content_rows || self.prev.len() != needed;
        if do_full {
            self.prev = vec![CellSnap::Blank; needed];
            self.cols = cols;
            self.rows = content_rows;
        }
        let mut body: Vec<u8> = Vec::new();
        for row in 0..content_rows {
            let base = row as usize * cols as usize;
            let mut col = 0u16;
            while col < cols {
                let idx = base + col as usize;
                let cell = screen.cell(row, col);
                let snap = snap_of(cell);
                let is_cont = matches!(snap, CellSnap::Cont);
                // 宽字符后半永不单独重画(被前半字形覆盖);其余 cell 变化才重画
                if !is_cont && (do_full || self.prev[idx] != snap) {
                    emit_cell(&mut body, row, col, cell)?;
                }
                self.prev[idx] = snap;
                col += 1;
            }
        }

        // ── tab 栏:仅在标题/active/滚动态变化时重画(避免每帧写屏抹掉选区)──
        let tab_changed = do_full
            || self.tab_titles.as_slice() != titles
            || self.tab_active != active
            || self.tab_scrolled != scrolled
            || self.tab_mouse_off != mouse_off
            || self.tab_renaming != renaming;
        let mut bar: Vec<u8> = Vec::new();
        if tab_changed {
            self.bar_hit = draw_tabbar(
                &mut bar, cols, bar_row, titles, active, scrolled, mouse_off, renaming, theme,
            )?;
            self.tab_titles = titles.to_vec();
            self.tab_active = active;
            self.tab_scrolled = scrolled;
            self.tab_mouse_off = mouse_off;
            self.tab_renaming = renaming;
        }

        // ── 浮层(菜单/模态);出现时 main 必置 force_full → 必走 emit 分支 ──
        let mut overlay: Vec<u8> = Vec::new();
        if let Some((anchor, sel, items)) = menu {
            draw_menu(&mut overlay, bar_row, anchor, cols, sel, theme, items)?;
        }
        if let Some(lines) = modal {
            draw_modal(&mut overlay, cols, term_rows, lines, theme)?;
        }

        // ── 光标目标(行列须在绘制区内;菜单/模态打开时隐藏)──
        let cur = if show_cursor && menu.is_none() && modal.is_none() {
            let (crow, ccol) = screen.cursor_position();
            if crow < bar_row && ccol < cols {
                Some((ccol, crow))
            } else {
                None
            }
        } else {
            None
        };
        let cursor_changed = cur != self.prev_cursor;

        // ── 啥都没变 → 一个字节都不发(保住终端原生选区);命中区返回缓存 ──
        if body.is_empty() && bar.is_empty() && overlay.is_empty() && !cursor_changed {
            return Ok(self.bar_hit.clone());
        }

        // ── 确实要画:隐藏光标 → 内容 → tab 栏 → 浮层 → 光标 → flush ──
        queue!(out, cursor::Hide)?;
        out.write_all(&body)?;
        out.write_all(&bar)?;
        out.write_all(&overlay)?;
        if let Some((ccol, crow)) = cur {
            queue!(out, cursor::MoveTo(ccol, crow), cursor::Show)?;
        }
        self.prev_cursor = cur;
        queue!(out, SetAttribute(Attribute::Reset), ResetColor)?; // 收尾清属性+颜色,防末个 cell 的 bold/reverse 泄漏出帧
        out.flush()?;
        Ok(self.bar_hit.clone())
    }
}

/// 返回 (各 tab 列区间, `+` 新建按钮列区间)。`+` 放不下(剩余 <3 列)时为 None。
#[allow(clippy::too_many_arguments)]
fn draw_tabbar<W: Write>(
    out: &mut W,
    cols: u16,
    bar_row: u16,
    titles: &[String],
    active: usize,
    scrolled: bool,
    mouse_off: bool,
    renaming: bool,
    theme: &Theme,
) -> Result<BarHit> {
    queue!(
        out,
        cursor::MoveTo(0, bar_row),
        SetAttribute(Attribute::Reset),
        ResetColor
    )?;

    let mut ranges: Vec<(u16, u16)> = Vec::with_capacity(titles.len());
    let mut col: u16 = 0;
    for (i, title) in titles.iter().enumerate() {
        if col >= cols {
            break;
        }
        // 重命名编辑态:被编辑的(active)tab 末尾加光标块 ▏ 作可视反馈
        let editing = renaming && i == active;
        let label = if editing {
            format!(" {}:{}▏ ", i + 1, title)
        } else {
            format!(" {}:{} ", i + 1, title)
        };
        // 按显示宽度截断到剩余列(中文/全宽占 2 列;不切半个全宽字符),既防溢出换行,
        // 又保证点击命中区间与屏幕实际显示列一致
        let (vis, w) = truncate_to_width(&label, cols - col);
        if w == 0 {
            break;
        }
        let start = col;
        if editing {
            // 编辑态高亮:黄底黑字,醒目区别于普通 active 的反显,明确"正在改名"
            set_style(out, Some(Color::Black), Some(Color::DarkYellow), false)?;
        } else if i == active {
            set_style(out, theme.tab_active_fg, theme.tab_active_bg, true)?;
        } else {
            set_style(out, theme.tab_inactive_fg, None, false)?;
        }
        queue!(out, Print(&vis))?;
        reset_style(out)?;
        col = col.saturating_add(w);
        ranges.push((start, col.saturating_sub(1)));
    }

    // `+` 新建按钮:紧跟最后一个 tab,占 3 列(" + ");剩余 <3 列则不画(plus=None)
    let plus = if cols.saturating_sub(col) >= 3 {
        let start = col;
        set_style(out, theme.menu_fg, theme.menu_bg, false)?;
        queue!(out, Print(" + "))?;
        reset_style(out)?;
        col += 3;
        Some((start, col - 1))
    } else {
        None
    };

    // 右侧提示:[MOUSE OFF]/[SCROLL] 状态标签 + 快捷键提示
    let mut tags = String::new();
    if mouse_off {
        tags.push_str("[MOUSE OFF] ");
    }
    if scrolled {
        tags.push_str("[SCROLL] ");
    }
    let hint = format!(" {tags}Alt+1-9 switch  Alt+t new  Alt+w close  Alt+q quit ");
    if col < cols {
        let remaining = (cols - col) as usize;
        let hint_w = UnicodeWidthStr::width(hint.as_str());
        let text: String = if hint_w <= remaining {
            format!("{}{}", " ".repeat(remaining - hint_w), hint)
        } else {
            " ".repeat(remaining)
        };
        set_style(out, theme.hint_fg, None, false)?;
        queue!(out, Print(text))?;
        reset_style(out)?;
    }

    Ok((ranges, plus))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plus_button_after_last_tab_when_wide() {
        let mut buf: Vec<u8> = Vec::new();
        let titles = vec!["a".to_string()];
        let (ranges, plus) =
            draw_tabbar(&mut buf, 80, 0, &titles, 0, false, false, false, &Theme::default()).unwrap();
        // " 1:a " = 5 列 → tab 区间 (0,4);+ 紧接其后,占 (5,7)
        assert_eq!(ranges, vec![(0, 4)]);
        let plus = plus.expect("宽终端应有 + 按钮");
        assert_eq!(plus, (5, 7));
        assert_eq!(plus.0, ranges.last().unwrap().1 + 1); // 紧贴最后一个 tab
    }

    #[test]
    fn no_plus_button_when_too_narrow() {
        let mut buf: Vec<u8> = Vec::new();
        let titles = vec!["a".to_string()]; // " 1:a " 占满 5 列,cols=6 仅剩 1 列 (<3)
        let (_ranges, plus) =
            draw_tabbar(&mut buf, 6, 0, &titles, 0, false, false, false, &Theme::default()).unwrap();
        assert_eq!(plus, None);
    }
}
