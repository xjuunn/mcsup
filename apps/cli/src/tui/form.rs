//! 表单 / 模态框架：文本输入、选择器、保存 / 取消
//!
//! 供服务设置、后续建服向导、整合包搜索等复用。只做「收集字段值」与导航，
//! 提交后由 [`super::app::App`] 交给数据源执行——表单不认识 service。

use crossterm::event::{KeyCode, KeyModifiers};

use super::keys::Chord;

/// 字段类型
pub(crate) enum FieldKind {
    /// 自由文本
    Text,
    /// 在给定选项间循环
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
    pub(crate) fn text(key: &str, label: &str, value: impl Into<String>) -> Self {
        Self {
            key: key.to_owned(),
            label: label.to_owned(),
            value: value.into(),
            kind: FieldKind::Text,
        }
    }

    /// 选择字段
    pub(crate) fn choice(
        key: &str,
        label: &str,
        value: impl Into<String>,
        options: Vec<String>,
    ) -> Self {
        Self {
            key: key.to_owned(),
            label: label.to_owned(),
            value: value.into(),
            kind: FieldKind::Choice(options),
        }
    }
}

/// 表单
pub(crate) struct Form {
    /// 标题
    pub(crate) title: String,
    /// 字段
    pub(crate) fields: Vec<Field>,
    /// 当前行（`0..fields.len()` 是字段，`fields.len()` 是「保存」）
    pub(crate) selected: usize,
    /// 是否正在编辑当前文本字段
    pub(crate) editing: bool,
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

/// 处理一个按键后的结果
pub(crate) enum FormOutcome {
    /// 继续编辑
    None,
    /// 取消
    Cancel,
    /// 提交（键值对）
    Submit(Vec<(String, String)>),
}

impl Form {
    /// 新建
    pub(crate) fn new(title: impl Into<String>, fields: Vec<Field>) -> Self {
        Self {
            title: title.into(),
            fields,
            selected: 0,
            editing: false,
        }
    }

    /// 处理按键
    pub(crate) fn handle(&mut self, chord: Chord) -> FormOutcome {
        if self.editing {
            self.edit_key(chord);
            return FormOutcome::None;
        }
        match chord.code {
            KeyCode::Esc => return FormOutcome::Cancel,
            KeyCode::Up | KeyCode::Char('k') => self.prev(),
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => self.next(),
            KeyCode::Enter => {
                if self.selected >= self.fields.len() {
                    let pairs = self
                        .fields
                        .iter()
                        .map(|f| (f.key.clone(), f.value.clone()))
                        .collect();
                    return FormOutcome::Submit(pairs);
                }
                if matches!(self.fields[self.selected].kind, FieldKind::Text) {
                    self.editing = true;
                } else {
                    self.cycle_choice();
                }
            }
            _ => {}
        }
        FormOutcome::None
    }

    fn edit_key(&mut self, chord: Chord) {
        match chord.code {
            KeyCode::Char(c) if !chord.mods.contains(KeyModifiers::CONTROL) => {
                if let Some(f) = self.fields.get_mut(self.selected) {
                    f.value.push(c);
                }
            }
            KeyCode::Backspace => {
                if let Some(f) = self.fields.get_mut(self.selected) {
                    f.value.pop();
                }
            }
            KeyCode::Enter | KeyCode::Esc => self.editing = false,
            KeyCode::Tab | KeyCode::Down => {
                self.editing = false;
                self.next();
            }
            KeyCode::Up => {
                self.editing = false;
                self.prev();
            }
            _ => {}
        }
    }

    fn cycle_choice(&mut self) {
        let options = match &self.fields[self.selected].kind {
            FieldKind::Choice(options) => options.clone(),
            FieldKind::Text => return,
        };
        if options.is_empty() {
            return;
        }
        let current = &self.fields[self.selected].value;
        let idx = options.iter().position(|o| o == current).unwrap_or(0);
        self.fields[self.selected]
            .value
            .clone_from(&options[(idx + 1) % options.len()]);
    }

    fn next(&mut self) {
        let n = self.fields.len() + 1;
        self.selected = (self.selected + 1) % n;
    }

    fn prev(&mut self) {
        let n = self.fields.len() + 1;
        self.selected = (self.selected + n - 1) % n;
    }
}

/// 列表选择浮层：上下移动 + 回车选中（建服选变体 / 版本等）
pub(crate) struct Picker {
    /// 标题
    pub(crate) title: String,
    /// 候选项
    pub(crate) items: Vec<String>,
    /// 当前选中下标
    pub(crate) selected: usize,
}

/// 选择结果
pub(crate) enum PickerOutcome {
    /// 继续等待
    None,
    /// 取消
    Cancel,
    /// 选中某项
    Choose(String),
}

impl Picker {
    /// 新建（默认选中第一项）
    pub(crate) fn new(title: impl Into<String>, items: Vec<String>) -> Self {
        Self {
            title: title.into(),
            items,
            selected: 0,
        }
    }

    /// 处理按键
    pub(crate) fn handle(&mut self, chord: Chord) -> PickerOutcome {
        match chord.code {
            KeyCode::Esc => PickerOutcome::Cancel,
            KeyCode::Up | KeyCode::Char('k') => {
                self.move_by(-1);
                PickerOutcome::None
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.move_by(1);
                PickerOutcome::None
            }
            KeyCode::Home => {
                self.selected = 0;
                PickerOutcome::None
            }
            KeyCode::End => {
                self.selected = self.items.len().saturating_sub(1);
                PickerOutcome::None
            }
            KeyCode::Enter => match self.items.get(self.selected) {
                Some(item) => PickerOutcome::Choose(item.clone()),
                None => PickerOutcome::None,
            },
            _ => PickerOutcome::None,
        }
    }

    fn move_by(&mut self, delta: isize) {
        if self.items.is_empty() {
            return;
        }
        let n = self.items.len().cast_signed();
        self.selected = (self.selected.cast_signed() + delta)
            .rem_euclid(n)
            .cast_unsigned();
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
    fn navigation_wraps_over_fields_and_save() {
        let mut f = sample();
        // 3 行：0 ram, 1 autostart, 2 保存
        f.handle(chord(KeyCode::Down));
        assert_eq!(f.selected, 1);
        f.handle(chord(KeyCode::Down));
        assert_eq!(f.selected, 2);
        f.handle(chord(KeyCode::Down));
        assert_eq!(f.selected, 0);
        f.handle(chord(KeyCode::Up));
        assert_eq!(f.selected, 2);
    }

    #[test]
    fn edit_text_field() {
        let mut f = sample();
        f.handle(chord(KeyCode::Enter)); // 进入编辑
        assert!(f.editing);
        f.handle(chord(KeyCode::Backspace)); // 删一个
        f.handle(chord(KeyCode::Char('0')));
        f.handle(chord(KeyCode::Enter)); // 提交字段
        assert!(!f.editing);
        assert_eq!(f.fields[0].value, "2040");
    }

    #[test]
    fn choice_cycles() {
        let mut f = sample();
        f.selected = 1;
        f.handle(chord(KeyCode::Enter));
        assert_eq!(f.fields[1].value, "false");
        f.handle(chord(KeyCode::Enter));
        assert_eq!(f.fields[1].value, "true");
    }

    #[test]
    fn submit_returns_pairs() {
        let mut f = sample();
        f.selected = 2; // 保存行
        match f.handle(chord(KeyCode::Enter)) {
            FormOutcome::Submit(pairs) => {
                assert_eq!(pairs[0], ("ram".to_owned(), "2048".to_owned()));
            }
            _ => panic!("expected submit"),
        }
    }

    #[test]
    fn esc_cancels() {
        let mut f = sample();
        assert!(matches!(f.handle(chord(KeyCode::Esc)), FormOutcome::Cancel));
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
        // 差一个字符，回车不通过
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

    #[test]
    fn picker_moves_and_chooses() {
        let mut p = Picker::new("变体", vec!["vanilla".into(), "paper".into()]);
        assert!(matches!(
            p.handle(chord(KeyCode::Down)),
            PickerOutcome::None
        ));
        assert_eq!(p.selected, 1);
        // 环绕
        assert!(matches!(
            p.handle(chord(KeyCode::Down)),
            PickerOutcome::None
        ));
        assert_eq!(p.selected, 0);
        assert!(matches!(p.handle(chord(KeyCode::Up)), PickerOutcome::None));
        assert_eq!(p.selected, 1);
        match p.handle(chord(KeyCode::Enter)) {
            PickerOutcome::Choose(item) => assert_eq!(item, "paper"),
            _ => panic!("expected choose"),
        }
    }

    #[test]
    fn picker_esc_cancels_and_empty_is_safe() {
        let mut p = Picker::new("空", Vec::new());
        assert!(matches!(
            p.handle(chord(KeyCode::Down)),
            PickerOutcome::None
        ));
        assert!(matches!(
            p.handle(chord(KeyCode::Enter)),
            PickerOutcome::None
        ));
        assert!(matches!(
            p.handle(chord(KeyCode::Esc)),
            PickerOutcome::Cancel
        ));
    }
}
