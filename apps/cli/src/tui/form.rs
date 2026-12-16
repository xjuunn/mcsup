//! 表单 / 模态框架：单步表单、带过滤的列表选择、确认
//!
//! 供服务设置、建服向导、整合包搜索等复用。只做「收集字段值」与导航，
//! 提交后由 [`super::app::App`] 交给数据源执行——表单不认识 service。
//!
//! 三种可复用浮层组件：
//! - [`Form`]：单步表单，每次只显示一项，回车推进，文本自动聚焦
//! - [`Picker`]：带过滤输入与「加载中」状态的列表选择
//! - [`Confirm`]：是 / 否确认，或输入指定文本确认

use crossterm::event::{KeyCode, KeyModifiers};

use super::keys::Chord;

/// 字段类型
pub(crate) enum FieldKind {
    /// 自由文本
    Text,
    /// 在给定选项间循环（左右键切换）
    Choice(Vec<String>),
}

/// 一个字段
pub(crate) struct Field {
    /// 键名（提交时用，如 `java-version`）
    pub(crate) key: String,
    /// 展示标签
    pub(crate) label: String,
    /// 当前值
    pub(crate) value: String,
    /// 类型
    pub(crate) kind: FieldKind,
}

impl Field {
    /// 文本字段
    pub(crate) fn text(key: &str, label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.to_owned(),
            label: label.into(),
            value: value.into(),
            kind: FieldKind::Text,
        }
    }

    /// 选择字段
    pub(crate) fn choice(
        key: &str,
        label: impl Into<String>,
        value: impl Into<String>,
        options: Vec<String>,
    ) -> Self {
        Self {
            key: key.to_owned(),
            label: label.into(),
            value: value.into(),
            kind: FieldKind::Choice(options),
        }
    }
}

/// 单步表单：一次只显示一项，回车推进到下一项，最后一项回车提交
pub(crate) struct Form {
    /// 标题
    pub(crate) title: String,
    /// 字段
    pub(crate) fields: Vec<Field>,
    /// 当前字段下标
    pub(crate) selected: usize,
}

/// 处理一个按键后的结果
pub(crate) enum FormOutcome {
    /// 继续
    None,
    /// 取消
    Cancel,
    /// 提交（键值对）
    Submit(Vec<(String, String)>),
}

impl Form {
    /// 新建（从第一项开始）
    pub(crate) fn new(title: impl Into<String>, fields: Vec<Field>) -> Self {
        Self {
            title: title.into(),
            fields,
            selected: 0,
        }
    }

    /// 当前字段
    pub(crate) fn current(&self) -> Option<&Field> {
        self.fields.get(self.selected)
    }

    /// 进度 `(当前, 总数)`（1 起）
    pub(crate) fn step(&self) -> (usize, usize) {
        (self.selected + 1, self.fields.len())
    }

    /// 是否在最后一项
    pub(crate) fn is_last(&self) -> bool {
        self.selected + 1 >= self.fields.len()
    }

    /// 处理按键
    ///
    /// 文本字段自动聚焦（直接输入即改值）；选择字段用左右键切换取值；
    /// `Tab` / `↓` 下一项，`Shift+Tab` / `↑` 上一项，`Enter` 推进 / 最后一项提交。
    pub(crate) fn handle(&mut self, chord: Chord) -> FormOutcome {
        match chord.code {
            KeyCode::Esc => return FormOutcome::Cancel,
            KeyCode::Tab | KeyCode::Down => self.next(),
            KeyCode::BackTab | KeyCode::Up => self.prev(),
            KeyCode::Enter => {
                if self.is_last() {
                    return FormOutcome::Submit(self.collect());
                }
                self.next();
            }
            KeyCode::Left => self.cycle_choice(-1),
            KeyCode::Right => self.cycle_choice(1),
            KeyCode::Backspace => self.pop_char(),
            KeyCode::Char(c) if !chord.mods.contains(KeyModifiers::CONTROL) => self.push_char(c),
            _ => {}
        }
        FormOutcome::None
    }

    fn collect(&self) -> Vec<(String, String)> {
        self.fields
            .iter()
            .map(|f| (f.key.clone(), f.value.clone()))
            .collect()
    }

    fn push_char(&mut self, c: char) {
        if let Some(f) = self.fields.get_mut(self.selected)
            && matches!(&f.kind, FieldKind::Text)
        {
            f.value.push(c);
        }
    }

    fn pop_char(&mut self) {
        if let Some(f) = self.fields.get_mut(self.selected)
            && matches!(&f.kind, FieldKind::Text)
        {
            f.value.pop();
        }
    }

    fn cycle_choice(&mut self, delta: isize) {
        let Some(f) = self.fields.get_mut(self.selected) else {
            return;
        };
        let options = match &f.kind {
            FieldKind::Choice(options) => options.clone(),
            FieldKind::Text => return,
        };
        if options.is_empty() {
            return;
        }
        let idx = options.iter().position(|o| *o == f.value).unwrap_or(0);
        let n = options.len().cast_signed();
        let next = (idx.cast_signed() + delta).rem_euclid(n).cast_unsigned();
        f.value.clone_from(&options[next]);
    }

    fn next(&mut self) {
        let n = self.fields.len();
        if n > 0 {
            self.selected = (self.selected + 1) % n;
        }
    }

    fn prev(&mut self) {
        let n = self.fields.len();
        if n > 0 {
            self.selected = (self.selected + n - 1) % n;
        }
    }
}

/// 列表选择浮层：顶部过滤输入 + 可滚动列表，可显示「加载中」
pub(crate) struct Picker {
    /// 标题
    pub(crate) title: String,
    /// 全部候选项
    pub(crate) items: Vec<String>,
    /// 过滤文本
    pub(crate) filter: String,
    /// 当前选中下标（相对过滤后的列表）
    pub(crate) selected: usize,
    /// 是否正在加载候选项
    pub(crate) loading: bool,
    /// 加载失败原因
    pub(crate) error: Option<String>,
    /// 过滤框非空时回车改为触发远端搜索（整合包等需要联网检索的列表）
    pub(crate) search_on_enter: bool,
}

/// 选择结果
pub(crate) enum PickerOutcome {
    /// 继续
    None,
    /// 取消
    Cancel,
    /// 选中某项
    Choose(String),
    /// 用当前过滤文本发起远端搜索
    Search(String),
}

impl Picker {
    /// 新建（默认选中第一项）
    pub(crate) fn new(title: impl Into<String>, items: Vec<String>) -> Self {
        Self {
            title: title.into(),
            items,
            filter: String::new(),
            selected: 0,
            loading: false,
            error: None,
            search_on_enter: false,
        }
    }

    /// 进入加载态（清空旧列表，保留标题可改）
    pub(crate) fn begin_loading(&mut self, title: impl Into<String>) {
        self.title = title.into();
        self.items.clear();
        self.filter.clear();
        self.selected = 0;
        self.loading = true;
        self.error = None;
    }

    /// 加载完成，填入候选项
    pub(crate) fn set_items(&mut self, items: Vec<String>) {
        self.items = items;
        self.filter.clear();
        self.selected = 0;
        self.loading = false;
        self.error = None;
    }

    /// 加载失败
    pub(crate) fn set_error(&mut self, message: impl Into<String>) {
        self.loading = false;
        self.error = Some(message.into());
    }

    /// 过滤后的候选项
    pub(crate) fn filtered(&self) -> Vec<&String> {
        let needle = self.filter.trim().to_lowercase();
        if needle.is_empty() {
            self.items.iter().collect()
        } else {
            self.items
                .iter()
                .filter(|item| item.to_lowercase().contains(&needle))
                .collect()
        }
    }

    /// 处理按键
    pub(crate) fn handle(&mut self, chord: Chord) -> PickerOutcome {
        // 加载中只允许取消
        if self.loading {
            return match chord.code {
                KeyCode::Esc => PickerOutcome::Cancel,
                _ => PickerOutcome::None,
            };
        }
        match chord.code {
            KeyCode::Esc => PickerOutcome::Cancel,
            KeyCode::Up | KeyCode::BackTab => {
                self.move_by(-1);
                PickerOutcome::None
            }
            KeyCode::Down | KeyCode::Tab => {
                self.move_by(1);
                PickerOutcome::None
            }
            KeyCode::Home => {
                self.selected = 0;
                PickerOutcome::None
            }
            KeyCode::End => {
                self.selected = self.filtered().len().saturating_sub(1);
                PickerOutcome::None
            }
            KeyCode::Enter => {
                // 需要远端搜索时，过滤框非空即按它检索；清空过滤后回车才是选中
                if self.search_on_enter {
                    let keyword = self.filter.trim();
                    if !keyword.is_empty() {
                        return PickerOutcome::Search(keyword.to_owned());
                    }
                }
                let chosen = self.filtered().get(self.selected).map(|s| (*s).clone());
                chosen.map_or(PickerOutcome::None, PickerOutcome::Choose)
            }
            KeyCode::Backspace => {
                self.filter.pop();
                self.selected = 0;
                PickerOutcome::None
            }
            KeyCode::Char(c) if !chord.mods.contains(KeyModifiers::CONTROL) => {
                self.filter.push(c);
                self.selected = 0;
                PickerOutcome::None
            }
            _ => PickerOutcome::None,
        }
    }

    fn move_by(&mut self, delta: isize) {
        let n = self.filtered().len();
        if n == 0 {
            return;
        }
        let n = n.cast_signed();
        self.selected = (self.selected.cast_signed() + delta)
            .rem_euclid(n)
            .cast_unsigned();
    }
}

/// 危险操作确认浮层
///
/// 普通确认用 `y`/`Enter` 通过、`n`/`Esc` 取消；删除等需要输入确认文本（如
/// 服务器名）的用 [`Confirm::typed`]，只有输入完全一致才允许确认。
pub(crate) struct Confirm {
    /// 标题
    pub(crate) title: String,
    /// 说明文字
    pub(crate) message: String,
    /// 需要输入的确认文本（`None` = 仅 y/n）
    pub(crate) expect: Option<String>,
    /// 已输入文本
    pub(crate) input: String,
}

/// 确认结果
pub(crate) enum ConfirmOutcome {
    /// 继续等待
    None,
    /// 取消
    Cancel,
    /// 确认执行
    Confirm,
}

impl Confirm {
    /// 普通确认（y/n）
    pub(crate) fn new(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            expect: None,
            input: String::new(),
        }
    }

    /// 需要输入确认文本的确认（如删除服务器时输入服务器名）
    pub(crate) fn typed(
        title: impl Into<String>,
        message: impl Into<String>,
        expect: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            expect: Some(expect.into()),
            input: String::new(),
        }
    }

    /// 确认文本是否已满足
    fn matched(&self) -> bool {
        self.expect
            .as_ref()
            .is_none_or(|want| self.input.trim() == want.trim())
    }

    /// 处理按键
    pub(crate) fn handle(&mut self, chord: Chord) -> ConfirmOutcome {
        match chord.code {
            KeyCode::Esc => ConfirmOutcome::Cancel,
            KeyCode::Enter => {
                if self.matched() {
                    ConfirmOutcome::Confirm
                } else {
                    ConfirmOutcome::None
                }
            }
            KeyCode::Backspace => {
                self.input.pop();
                ConfirmOutcome::None
            }
            KeyCode::Char('y') if self.expect.is_none() => ConfirmOutcome::Confirm,
            KeyCode::Char('n') if self.expect.is_none() => ConfirmOutcome::Cancel,
            KeyCode::Char(c) if !chord.mods.contains(KeyModifiers::CONTROL) => {
                self.input.push(c);
                ConfirmOutcome::None
            }
            _ => ConfirmOutcome::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(code: KeyCode) -> Chord {
        Chord {
            code,
            mods: KeyModifiers::NONE,
        }
    }

    fn sample() -> Form {
        Form::new(
            "t",
            vec![
                Field::text("ram", "内存", "2048"),
                Field::choice(
                    "autostart",
                    "自启",
                    "true",
                    vec!["true".into(), "false".into()],
                ),
            ],
        )
    }

    #[test]
    fn form_advances_on_enter_and_submits_last() {
        let mut f = sample();
        // 第一项回车 → 第二项
        assert!(matches!(f.handle(chord(KeyCode::Enter)), FormOutcome::None));
        assert_eq!(f.selected, 1);
        // 最后一项回车 → 提交
        match f.handle(chord(KeyCode::Enter)) {
            FormOutcome::Submit(pairs) => {
                assert_eq!(pairs[0], ("ram".to_owned(), "2048".to_owned()));
            }
            _ => panic!("expected submit"),
        }
    }

    #[test]
    fn form_text_autofocus_edits() {
        let mut f = sample();
        // 无需进入编辑：直接输入即改当前文本字段
        f.handle(chord(KeyCode::Backspace));
        f.handle(chord(KeyCode::Char('0')));
        assert_eq!(f.fields[0].value, "2040");
    }

    #[test]
    fn form_tab_and_backtab_navigate() {
        let mut f = sample();
        f.handle(chord(KeyCode::Tab));
        assert_eq!(f.selected, 1);
        f.handle(chord(KeyCode::BackTab));
        assert_eq!(f.selected, 0);
    }

    #[test]
    fn form_choice_cycles_with_arrows() {
        let mut f = sample();
        f.selected = 1;
        f.handle(chord(KeyCode::Right));
        assert_eq!(f.fields[1].value, "false");
        f.handle(chord(KeyCode::Left));
        assert_eq!(f.fields[1].value, "true");
    }

    #[test]
    fn form_esc_cancels() {
        let mut f = sample();
        assert!(matches!(f.handle(chord(KeyCode::Esc)), FormOutcome::Cancel));
    }

    #[test]
    fn picker_moves_and_chooses() {
        let mut p = Picker::new("变体", vec!["vanilla".into(), "paper".into()]);
        assert!(matches!(
            p.handle(chord(KeyCode::Down)),
            PickerOutcome::None
        ));
        assert_eq!(p.selected, 1);
        assert!(matches!(
            p.handle(chord(KeyCode::Down)),
            PickerOutcome::None
        ));
        assert_eq!(p.selected, 0);
        assert!(matches!(
            p.handle(chord(KeyCode::BackTab)),
            PickerOutcome::None
        ));
        assert_eq!(p.selected, 1);
        match p.handle(chord(KeyCode::Enter)) {
            PickerOutcome::Choose(item) => assert_eq!(item, "paper"),
            _ => panic!("expected choose"),
        }
    }

    #[test]
    fn picker_filters() {
        let mut p = Picker::new("t", vec!["1.20.1".into(), "1.21.1".into()]);
        for c in "21".chars() {
            p.handle(chord(KeyCode::Char(c)));
        }
        assert_eq!(p.filter, "21");
        let filtered = p.filtered();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0], "1.21.1");
    }

    #[test]
    fn picker_search_on_enter_uses_filter_until_cleared() {
        let mut p = Picker::new("t", vec![]);
        p.search_on_enter = true;
        for c in "opt".chars() {
            p.handle(chord(KeyCode::Char(c)));
        }
        match p.handle(chord(KeyCode::Enter)) {
            PickerOutcome::Search(keyword) => assert_eq!(keyword, "opt"),
            _ => panic!("expected search"),
        }
        // 无输入时回车仍是选中（空列表 → None，不误触发搜索）
        p.filter.clear();
        assert!(matches!(
            p.handle(chord(KeyCode::Enter)),
            PickerOutcome::None
        ));
    }

    #[test]
    fn picker_loading_ignores_input_except_esc() {
        let mut p = Picker::new("t", vec![]);
        p.begin_loading("加载");
        assert!(p.loading);
        assert!(matches!(
            p.handle(chord(KeyCode::Enter)),
            PickerOutcome::None
        ));
        assert!(matches!(
            p.handle(chord(KeyCode::Esc)),
            PickerOutcome::Cancel
        ));
    }

    #[test]
    fn picker_empty_is_safe() {
        let mut p = Picker::new("空", Vec::new());
        assert!(matches!(
            p.handle(chord(KeyCode::Down)),
            PickerOutcome::None
        ));
        assert!(matches!(
            p.handle(chord(KeyCode::Enter)),
            PickerOutcome::None
        ));
    }

    #[test]
    fn confirm_yes_no() {
        let mut c = Confirm::new("t", "m");
        assert!(matches!(
            c.handle(chord(KeyCode::Char('y'))),
            ConfirmOutcome::Confirm
        ));
        let mut c = Confirm::new("t", "m");
        assert!(matches!(
            c.handle(chord(KeyCode::Char('n'))),
            ConfirmOutcome::Cancel
        ));
    }

    #[test]
    fn confirm_typed_requires_exact_match() {
        let mut c = Confirm::typed("删除", "输入名字", "survival");
        for ch in "surviva".chars() {
            assert!(matches!(
                c.handle(chord(KeyCode::Char(ch))),
                ConfirmOutcome::None
            ));
        }
        assert!(matches!(
            c.handle(chord(KeyCode::Enter)),
            ConfirmOutcome::None
        ));
        c.handle(chord(KeyCode::Char('l')));
        assert!(matches!(
            c.handle(chord(KeyCode::Enter)),
            ConfirmOutcome::Confirm
        ));
    }
}
