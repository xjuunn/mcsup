//! 可复用的单行文本编辑器：文本 + 光标位置 + 可视窗口换算
//!
//! TUI 里所有「单行输入」（控制台命令、`:` 命令、`/` 搜索）共用这一份编辑逻辑，
//! 避免每处各写一套光标 / 退格 / 插入。光标按**字符**计数（CJK 按 1 个字符，
//! 显示宽度由 [`visible_window`] 按 `unicode-width` 计算）。
//!
//! [`visible_window`] 负责把「可能比可用宽度更长的文本」裁成可见片段并给出光标
//! 在片段里的显示列，渲染层据此放置真实终端光标——这样中文输入法（IME）的候选
//! 框会跟随输入位置，而不是留在终端右下角导致整屏滚动。

use unicode_width::UnicodeWidthChar;

/// 单行编辑器：文本 + 光标（按字符计，范围 `0..=字符数`）
#[derive(Debug, Clone, Default)]
pub(crate) struct LineEdit {
    text: String,
    cursor: usize,
}

impl LineEdit {
    /// 新建空编辑器
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 以给定文本构造，光标置于末尾
    pub(crate) fn from_text(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.chars().count();
        Self { text, cursor }
    }

    /// 当前文本
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// 当前光标（字符下标）
    pub(crate) fn cursor(&self) -> usize {
        self.cursor
    }

    /// 是否为空
    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// 清空文本并把光标归零
    pub(crate) fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    /// 取出文本并重置为空（提交时用）
    pub(crate) fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.text)
    }

    /// 在光标处插入一个字符
    pub(crate) fn insert_char(&mut self, ch: char) {
        let byte = self.byte_at(self.cursor);
        self.text.insert(byte, ch);
        self.cursor += 1;
    }

    /// 在光标处插入一段文本
    pub(crate) fn push_str(&mut self, s: &str) {
        let byte = self.byte_at(self.cursor);
        self.text.insert_str(byte, s);
        self.cursor += s.chars().count();
    }

    /// 删除光标前一个字符
    pub(crate) fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        self.cursor -= 1;
        let start = self.byte_at(self.cursor);
        let end = self.byte_at(self.cursor + 1);
        self.text.replace_range(start..end, "");
    }

    /// 删除光标处的一个字符（Delete 键）
    pub(crate) fn delete(&mut self) {
        if self.cursor >= self.char_len() {
            return;
        }
        let start = self.byte_at(self.cursor);
        let end = self.byte_at(self.cursor + 1);
        self.text.replace_range(start..end, "");
    }

    /// 光标左移一个字符
    pub(crate) fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    /// 光标右移一个字符
    pub(crate) fn move_right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.char_len());
    }

    /// 光标移到行首
    pub(crate) fn move_home(&mut self) {
        self.cursor = 0;
    }

    /// 光标移到行尾
    pub(crate) fn move_end(&mut self) {
        self.cursor = self.char_len();
    }

    /// 字符总数
    fn char_len(&self) -> usize {
        self.text.chars().count()
    }

    /// 第 `char_idx` 个字符对应的字节偏移（越界返回文本长度）
    fn byte_at(&self, char_idx: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_idx)
            .map_or(self.text.len(), |(byte, _)| byte)
    }
}

impl std::ops::Deref for LineEdit {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

/// 计算单行编辑器的可视窗口：在 `avail` 列内显示文本并保证光标可见
///
/// 返回 `(可视文本, 光标在可视片段内的显示列)`。光标列保证落在 `0..avail`，
/// 因此渲染层可以把它直接当作终端光标列，不会写到行尾之外触发换行 / 滚动。
/// 文本比可用宽度短时原样返回全部文本。
pub(crate) fn visible_window(text: &str, cursor_char: usize, avail: usize) -> (String, usize) {
    if avail == 0 {
        return (String::new(), 0);
    }
    let chars: Vec<char> = text.chars().collect();
    let cursor_char = cursor_char.min(chars.len());
    // prefix[i] = 前 i 个字符的显示宽度
    let mut prefix = Vec::with_capacity(chars.len() + 1);
    prefix.push(0usize);
    for ch in &chars {
        let w = UnicodeWidthChar::width(*ch).unwrap_or(0);
        prefix.push(prefix.last().copied().unwrap_or(0) + w);
    }
    let cursor_col = prefix[cursor_char];
    // 光标在可视范围内时从 0 开始；否则右移起点，让光标落在最后一列之内
    let mut start_idx = 0;
    if cursor_col >= avail {
        for (i, &col) in prefix.iter().enumerate() {
            if i > cursor_char {
                break;
            }
            if cursor_col - col < avail {
                start_idx = i;
                break;
            }
        }
    }
    let base = prefix[start_idx];
    let mut out = String::new();
    let mut used = 0usize;
    for ch in &chars[start_idx..] {
        let w = UnicodeWidthChar::width(*ch).unwrap_or(0);
        if used + w > avail {
            break;
        }
        out.push(*ch);
        used += w;
    }
    let caret = cursor_col.saturating_sub(base).min(avail - 1);
    (out, caret)
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    fn display_width(s: &str) -> usize {
        UnicodeWidthStr::width(s)
    }

    #[test]
    fn insert_and_move_edit_in_middle() {
        let mut e = LineEdit::from_text("abcd");
        // 光标在末尾，左移两次到 b、c 之间
        e.move_left();
        e.move_left();
        e.insert_char('X');
        assert_eq!(e.text(), "abXcd");
        assert_eq!(e.cursor(), 3);
        e.backspace();
        assert_eq!(e.text(), "abcd");
        e.delete();
        assert_eq!(e.text(), "abd");
    }

    #[test]
    fn home_and_end_and_bounds() {
        let mut e = LineEdit::from_text("hi");
        e.move_home();
        assert_eq!(e.cursor(), 0);
        e.move_left();
        assert_eq!(e.cursor(), 0, "左移不越界");
        e.move_end();
        assert_eq!(e.cursor(), 2);
        e.move_right();
        assert_eq!(e.cursor(), 2, "右移不越界");
    }

    #[test]
    fn cjk_counts_as_one_char_for_cursor() {
        let mut e = LineEdit::from_text("中文");
        assert_eq!(e.cursor(), 2);
        e.move_left();
        e.insert_char('!');
        assert_eq!(e.text(), "中!文");
        e.backspace();
        assert_eq!(e.text(), "中文");
    }

    #[test]
    fn visible_window_shows_all_when_it_fits() {
        let (text, caret) = visible_window("hello", 2, 10);
        assert_eq!(text, "hello");
        assert_eq!(caret, 2);
    }

    #[test]
    fn visible_window_scrolls_to_keep_cursor_visible() {
        let text = "abcdefghij";
        // 光标在末尾（第 10 个字符），可用 5 列 → 光标必须在 0..5 内
        let (shown, caret) = visible_window(text, 10, 5);
        assert!(caret < 5, "光标列应在可视范围内: {caret}");
        assert!(!shown.is_empty());
        assert!(display_width(&shown) <= 5);
    }

    #[test]
    fn visible_window_handles_cjk_width() {
        let (shown, caret) = visible_window("中文abc", 2, 4);
        // "中文" 占 4 列，光标在其后 → 光标列需被压进 0..4
        assert!(caret < 4, "caret={caret}");
        assert!(display_width(&shown) <= 4);
    }

    #[test]
    fn visible_window_zero_width_is_safe() {
        assert_eq!(visible_window("abc", 1, 0), (String::new(), 0));
    }
}
