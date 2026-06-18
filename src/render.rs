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

/// 画一帧。返回 tab 栏每个 tab 的列区间 [(start,end)],供鼠标点击命中。
/// `term_rows` = 真实终端行数,用于在极小终端时不向屏幕外绘制。
#[allow(clippy::too_many_arguments)]
pub fn draw<W: Write>(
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
) -> Result<BarHit> {
    // tab 栏所在行:正常 = child_rows;真实终端过矮时夹住,不越界
    let bar_row = child_rows.min(term_rows.saturating_sub(1));

    queue!(out, cursor::Hide)?;

    // ── 子区域网格(只画到 bar_row 之上)──
    for row in 0..bar_row {
        queue!(out, cursor::MoveTo(0, row), SetAttribute(Attribute::Reset))?;
        let mut col = 0u16;
        while col < cols {
            if let Some(cell) = screen.cell(row, col) {
                if cell.is_wide_continuation() {
                    col += 1;
                    continue;
                }
                queue!(
                    out,
                    SetAttribute(Attribute::Reset),
                    SetForegroundColor(conv(cell.fgcolor())),
                    SetBackgroundColor(conv(cell.bgcolor()))
                )?;
                if cell.bold() {
                    queue!(out, SetAttribute(Attribute::Bold))?;
                }
                if cell.italic() {
                    queue!(out, SetAttribute(Attribute::Italic))?;
                }
                if cell.underline() {
                    queue!(out, SetAttribute(Attribute::Underlined))?;
                }
                if cell.inverse() {
                    queue!(out, SetAttribute(Attribute::Reverse))?;
                }
                let contents = cell.contents();
                if contents.is_empty() {
                    queue!(out, Print(" "))?;
                } else {
                    queue!(out, Print(contents))?;
                }
            } else {
                queue!(out, SetAttribute(Attribute::Reset), Print(" "))?;
            }
            col += 1;
        }
    }

    // ── 底部 tab 栏 ──
    let (ranges, plus) = draw_tabbar(out, cols, bar_row, titles, active, scrolled, theme)?;

    // ── 右键菜单浮层(在 tab 栏上方弹出)──
    if let Some((anchor, sel, items)) = menu {
        draw_menu(out, bar_row, anchor, cols, sel, theme, items)?;
    }

    // ── 居中模态浮层(确认/错误,盖在最上层)──
    if let Some(lines) = modal {
        draw_modal(out, cols, term_rows, lines, theme)?;
    }

    // ── 光标(行、列都必须在绘制区域内;菜单/模态打开时不显示光标)──
    if show_cursor && menu.is_none() && modal.is_none() {
        let (crow, ccol) = screen.cursor_position();
        if crow < bar_row && ccol < cols {
            queue!(out, cursor::MoveTo(ccol, crow), cursor::Show)?;
        }
    }
    queue!(out, ResetColor)?;
    out.flush()?;
    Ok((ranges, plus))
}

/// 返回 (各 tab 列区间, `+` 新建按钮列区间)。`+` 放不下(剩余 <3 列)时为 None。
fn draw_tabbar<W: Write>(
    out: &mut W,
    cols: u16,
    bar_row: u16,
    titles: &[String],
    active: usize,
    scrolled: bool,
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
        let label = format!(" {}:{} ", i + 1, title);
        // 按显示宽度截断到剩余列(中文/全宽占 2 列;不切半个全宽字符),既防溢出换行,
        // 又保证点击命中区间与屏幕实际显示列一致
        let (vis, w) = truncate_to_width(&label, cols - col);
        if w == 0 {
            break;
        }
        let start = col;
        if i == active {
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

    // 右侧提示 + 空格填充(按显示宽度算)
    let hint = if scrolled {
        " [SCROLL] Alt+1-9 switch  Alt+t new  Alt+w close  Alt+q quit "
    } else {
        " Alt+1-9 switch  Alt+t new  Alt+w close  Alt+q quit "
    };
    if col < cols {
        let remaining = (cols - col) as usize;
        let hint_w = UnicodeWidthStr::width(hint);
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
            draw_tabbar(&mut buf, 80, 0, &titles, 0, false, &Theme::default()).unwrap();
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
            draw_tabbar(&mut buf, 6, 0, &titles, 0, false, &Theme::default()).unwrap();
        assert_eq!(plus, None);
    }
}
