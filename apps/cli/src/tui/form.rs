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
use std::collections::BTreeSet;

use super::filter::{Filter, FilterOutcome};
use super::keys::Chord;

/// 内联选择字段允许的最大选项数；超过则回车打开选择列表
pub(crate) const MAX_INLINE_CHOICES: usize = 4;

/// 文本字段校验规则
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextRule {
    /// 任意文本
    Any,
    /// 必填（去空白后非空）
    Required,
    /// 十进制数字；空值表示未设置（允许），非空时须在范围内
    Digits {
        /// 最小值
        min: u64,
        /// 最大值
        max: u64,
    },
}

/// 字段校验失败原因
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldIssue {
    /// 必填项为空
    Required,
    /// 数字超出范围或格式非法
    InvalidNumber {
        /// 最小值
        min: u64,
        /// 最大值
        max: u64,
    },
}

/// 选择项：内部值 + 展示标签
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChoiceOption {
    /// 提交时使用的内部值
    pub(crate) value: String,
    /// 界面展示的本地化标签
    pub(crate) label: String,
}

impl ChoiceOption {
    /// 构造选择项
    pub(crate) fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}

/// 字段类型
pub(crate) enum FieldKind {
    /// 自由文本（带输入校验规则）
    Text(TextRule),
    /// 给定选项（少量选项内联切换，过多则回车打开列表）
    Choice(Vec<ChoiceOption>),
    /// 动态选项：回车时向数据源获取候选列表并打开选择面板
    Dynamic,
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
    /// 是否允许留空 / 选择「不设置」走默认行为
    optional: bool,
}

impl Field {
    /// 文本字段（不校验）
    pub(crate) fn text(key: &str, label: impl Into<String>, value: impl Into<String>) -> Self {
        Self::with_rule(key, label, value, TextRule::Any)
    }

    /// 必填文本字段
    pub(crate) fn required(key: &str, label: impl Into<String>, value: impl Into<String>) -> Self {
        Self::with_rule(key, label, value, TextRule::Required)
    }

    /// 数字字段（仅允许数字，且非空值须在 `[min, max]`）
    pub(crate) fn number(
        key: &str,
        label: impl Into<String>,
        value: impl Into<String>,
        min: u64,
        max: u64,
    ) -> Self {
        Self::with_rule(key, label, value, TextRule::Digits { min, max })
    }

    fn with_rule(
        key: &str,
        label: impl Into<String>,
        value: impl Into<String>,
        rule: TextRule,
    ) -> Self {
        Self {
            key: key.to_owned(),
            label: label.into(),
            value: value.into(),
            kind: FieldKind::Text(rule),
            optional: false,
        }
    }

    /// 选择字段
    pub(crate) fn choice(
        key: &str,
        label: impl Into<String>,
        value: impl Into<String>,
        options: Vec<ChoiceOption>,
    ) -> Self {
        Self {
            key: key.to_owned(),
            label: label.into(),
            value: value.into(),
            kind: FieldKind::Choice(options),
            optional: false,
        }
    }

    /// 当前值的展示文案（选择字段用本地化标签，其余原样）
    pub(crate) fn display_value(&self) -> &str {
        match &self.kind {
            FieldKind::Choice(options) => options
                .iter()
                .find(|option| option.value == self.value)
                .map_or(self.value.as_str(), |option| option.label.as_str()),
            FieldKind::Text(_) | FieldKind::Dynamic => &self.value,
        }
    }

    /// 按选择列表的展示标签反查内部值（仅静态选择字段）
    pub(crate) fn choice_value(&self, label: &str) -> Option<&str> {
        match &self.kind {
            FieldKind::Choice(options) => options
                .iter()
                .find(|option| option.label == label)
                .map(|option| option.value.as_str()),
            FieldKind::Text(_) | FieldKind::Dynamic => None,
        }
    }

    /// 动态选项字段：回车时通过数据源获取候选列表
    pub(crate) fn dynamic(key: &str, label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.to_owned(),
            label: label.into(),
            value: value.into(),
            kind: FieldKind::Dynamic,
            optional: false,
        }
    }

    /// 标记为可留空（空值 = 不设置，走系统默认）
    #[must_use]
    pub(crate) fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    /// 是否可留空
    pub(crate) fn is_optional(&self) -> bool {
        self.optional
    }

    /// 该字段是否应打开选择列表（动态选项或选项过多）
    pub(crate) fn needs_list(&self) -> bool {
        match &self.kind {
            FieldKind::Dynamic => true,
            FieldKind::Choice(options) => options.len() > MAX_INLINE_CHOICES,
            FieldKind::Text(_) => false,
        }
    }

    fn allows_char(&self, c: char) -> bool {
        match &self.kind {
            FieldKind::Text(TextRule::Digits { .. }) => c.is_ascii_digit(),
            FieldKind::Text(_) => true,
            FieldKind::Choice(_) | FieldKind::Dynamic => false,
        }
    }

    fn matches_filter(&self, needle_lower: &str) -> bool {
        Filter::matches_lower(
            needle_lower,
            &[
                self.key.as_str(),
                self.label.as_str(),
                self.value.as_str(),
                self.display_value(),
            ],
        )
    }

    fn validate(&self) -> Result<(), FieldIssue> {
        if self.optional && self.value.trim().is_empty() {
            return Ok(());
        }
        match &self.kind {
            FieldKind::Text(TextRule::Any) | FieldKind::Choice(_) | FieldKind::Dynamic => Ok(()),
            FieldKind::Text(TextRule::Required) => {
                if self.value.trim().is_empty() {
                    Err(FieldIssue::Required)
                } else {
                    Ok(())
                }
            }
            FieldKind::Text(TextRule::Digits { min, max }) => {
                let trimmed = self.value.trim();
                if trimmed.is_empty() {
                    return Ok(());
                }
                let parsed = trimmed
                    .parse::<u64>()
                    .map_err(|_| FieldIssue::InvalidNumber {
                        min: *min,
                        max: *max,
                    })?;
                if parsed < *min || parsed > *max {
                    return Err(FieldIssue::InvalidNumber {
                        min: *min,
                        max: *max,
                    });
                }
                Ok(())
            }
        }
    }
}

/// 表格式表单：一次显示全部字段列表，上下（j/k）选择，回车进入行内编辑或选择列表
///
/// 浏览态左侧为 label、右侧为当前值；回车在右侧值上直接编辑（文本就地输入、
/// 少量选择项用左右 / h/l / Tab 切换），动态或大量选项则打开选择列表；回车确认
/// 编辑，`y` 保存全部修改，`Esc` 在编辑态撤销修改、在浏览态取消整个表单（`n`
/// 在浏览态也取消）。不再用 `Ctrl+S` 保存。
pub(crate) struct Form {
    /// 标题
    pub(crate) title: String,
    /// 字段
    pub(crate) fields: Vec<Field>,
    /// 当前字段下标
    pub(crate) selected: usize,
    /// 正在行内编辑的字段下标（`None` = 浏览态）
    editing: Option<usize>,
    /// 进入编辑前的原值（Esc 撤销用）
    edit_backup: Option<String>,
    /// 文本编辑光标（字符下标）
    edit_cursor: usize,
    /// 当前字段的校验错误（编辑确认 / 保存校验失败时展示）
    issue: Option<FieldIssue>,
    /// 顶部过滤输入
    filter: Filter,
    /// 列表滚动视口
    pub(crate) scroll: super::widgets::ListScrollState,
}

/// 处理一个按键后的结果
pub(crate) enum FormOutcome {
    /// 继续
    None,
    /// 取消
    Cancel,
    /// 提交（键值对）
    Submit(Vec<(String, String)>),
    /// 请求打开选择列表（动态选项或选项过多）
    OpenList {
        /// 字段下标
        field: usize,
    },
}

impl Form {
    /// 新建（从第一项开始）
    pub(crate) fn new(title: impl Into<String>, fields: Vec<Field>) -> Self {
        Self {
            title: title.into(),
            fields,
            selected: 0,
            editing: None,
            edit_backup: None,
            edit_cursor: 0,
            issue: None,
            filter: Filter::new(),
            scroll: super::widgets::ListScrollState::new(),
        }
    }

    /// 取某字段（供 App 打开选择列表时读取 key / label / 选项）
    pub(crate) fn field(&self, index: usize) -> Option<&Field> {
        self.fields.get(index)
    }

    /// 当前字段校验错误
    pub(crate) fn issue(&self) -> Option<FieldIssue> {
        self.issue
    }

    /// 当前选中字段是否应打开选择列表
    pub(crate) fn selected_needs_list(&self) -> bool {
        self.fields
            .get(self.selected)
            .is_some_and(Field::needs_list)
    }

    /// 过滤输入组件
    pub(crate) fn filter(&self) -> &Filter {
        &self.filter
    }

    /// 当前过滤词下可见的字段下标（保持原顺序）
    pub(crate) fn visible_indices(&self) -> Vec<usize> {
        let needle = self.filter.needle_lower();
        if needle.is_empty() {
            return (0..self.fields.len()).collect();
        }
        self.fields
            .iter()
            .enumerate()
            .filter(|(_, field)| field.matches_filter(&needle))
            .map(|(index, _)| index)
            .collect()
    }

    /// 聚焦顶部过滤输入（结束正在进行的行内编辑，保留当前值）
    pub(crate) fn begin_filter(&mut self) {
        if self.editing.is_some() {
            self.editing = None;
            self.edit_backup = None;
        }
        self.filter.focus();
        self.issue = None;
    }

    /// 是否正在行内编辑
    pub(crate) fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// 正在编辑的字段下标
    pub(crate) fn editing(&self) -> Option<usize> {
        self.editing
    }

    /// 文本编辑光标（字符下标）
    pub(crate) fn edit_cursor(&self) -> usize {
        self.edit_cursor
    }

    /// 点击选中某一行；若正在编辑则先结束编辑（保留当前值）
    pub(crate) fn select(&mut self, index: usize) {
        if index >= self.fields.len() {
            return;
        }
        if self.editing.is_some() {
            self.editing = None;
            self.edit_backup = None;
        }
        self.filter.blur();
        self.selected = index;
        self.issue = None;
    }

    /// 开始编辑当前选中字段
    pub(crate) fn begin_edit(&mut self) -> bool {
        let Some(field) = self.fields.get(self.selected) else {
            return false;
        };
        self.editing = Some(self.selected);
        self.edit_backup = Some(field.value.clone());
        self.edit_cursor = field.value.chars().count();
        self.filter.blur();
        self.issue = None;
        true
    }

    /// 设置某字段的值（选择列表回填）
    pub(crate) fn set_value(&mut self, index: usize, value: String) {
        if let Some(field) = self.fields.get_mut(index) {
            field.value = value;
        }
        self.issue = None;
    }

    /// 处理按键
    pub(crate) fn handle(&mut self, chord: Chord) -> FormOutcome {
        if self.filter.focused() {
            return self.handle_filtering(chord);
        }
        if self.editing.is_some() {
            return self.handle_editing(chord);
        }
        match chord.code {
            KeyCode::Esc => {
                if !self.filter.is_empty() {
                    self.filter.clear();
                    self.selected = self.first_visible();
                    self.issue = None;
                    return FormOutcome::None;
                }
                return FormOutcome::Cancel;
            }
            KeyCode::Char('n' | 'N') => return FormOutcome::Cancel,
            KeyCode::Char('y' | 'Y') => return self.submit_checked(),
            KeyCode::Char('/') if !chord.mods.contains(KeyModifiers::CONTROL) => {
                self.begin_filter();
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => self.prev(),
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => self.next(),
            KeyCode::Enter => {
                if !self.visible_indices().contains(&self.selected) {
                    return FormOutcome::None;
                }
                if self.selected_needs_list() {
                    return FormOutcome::OpenList {
                        field: self.selected,
                    };
                }
                self.begin_edit();
            }
            _ => {}
        }
        FormOutcome::None
    }

    fn submit_checked(&mut self) -> FormOutcome {
        if let Err((index, issue)) = self.validate_all() {
            if !self.filter.is_empty() && !self.visible_indices().contains(&index) {
                self.filter.clear();
            }
            self.selected = index;
            self.begin_edit();
            self.issue = Some(issue);
            return FormOutcome::None;
        }
        self.issue = None;
        FormOutcome::Submit(self.collect())
    }

    fn handle_filtering(&mut self, chord: Chord) -> FormOutcome {
        match self.filter.handle_focused(chord) {
            FilterOutcome::NotHandled => match chord.code {
                KeyCode::Up | KeyCode::BackTab => self.prev(),
                KeyCode::Down | KeyCode::Tab => self.next(),
                _ => {}
            },
            FilterOutcome::Changed => {
                self.issue = None;
                if !self.visible_indices().contains(&self.selected) {
                    self.selected = self.first_visible();
                }
            }
            FilterOutcome::Handled => {}
            FilterOutcome::Confirmed => {
                self.issue = None;
            }
            FilterOutcome::Cancelled => {
                self.issue = None;
                self.selected = self.first_visible();
            }
        }
        FormOutcome::None
    }

    fn first_visible(&self) -> usize {
        self.visible_indices().into_iter().next().unwrap_or(0)
    }

    fn handle_editing(&mut self, chord: Chord) -> FormOutcome {
        let Some(idx) = self.editing else {
            return FormOutcome::None;
        };
        let Some(field) = self.fields.get_mut(idx) else {
            self.editing = None;
            return FormOutcome::None;
        };
        match chord.code {
            KeyCode::Esc => {
                if let Some(backup) = self.edit_backup.take() {
                    field.value = backup;
                }
                self.editing = None;
                self.edit_cursor = 0;
                self.issue = None;
            }
            KeyCode::Enter => {
                if let Err(issue) = field.validate() {
                    self.issue = Some(issue);
                    return FormOutcome::None;
                }
                self.editing = None;
                self.edit_backup = None;
                self.edit_cursor = 0;
                self.issue = None;
            }
            KeyCode::Left if matches!(field.kind, FieldKind::Text(_)) => {
                self.edit_cursor = self.edit_cursor.saturating_sub(1);
            }
            KeyCode::Right if matches!(field.kind, FieldKind::Text(_)) => {
                let len = field.value.chars().count();
                self.edit_cursor = (self.edit_cursor + 1).min(len);
            }
            KeyCode::Home if matches!(field.kind, FieldKind::Text(_)) => self.edit_cursor = 0,
            KeyCode::End if matches!(field.kind, FieldKind::Text(_)) => {
                self.edit_cursor = field.value.chars().count();
            }
            KeyCode::Left | KeyCode::Up | KeyCode::Char('h') | KeyCode::BackTab
                if matches!(field.kind, FieldKind::Choice(_)) =>
            {
                cycle_choice(field, -1);
                self.issue = None;
            }
            KeyCode::Right | KeyCode::Down | KeyCode::Char('l' | ' ') | KeyCode::Tab
                if matches!(field.kind, FieldKind::Choice(_)) =>
            {
                cycle_choice(field, 1);
                self.issue = None;
            }
            KeyCode::Backspace if matches!(field.kind, FieldKind::Text(_)) => {
                if self.edit_cursor > 0 {
                    let start = byte_at(&field.value, self.edit_cursor - 1);
                    let end = byte_at(&field.value, self.edit_cursor);
                    field.value.replace_range(start..end, "");
                    self.edit_cursor -= 1;
                    self.issue = None;
                }
            }
            KeyCode::Delete if matches!(field.kind, FieldKind::Text(_)) => {
                let len = field.value.chars().count();
                if self.edit_cursor < len {
                    let start = byte_at(&field.value, self.edit_cursor);
                    let end = byte_at(&field.value, self.edit_cursor + 1);
                    field.value.replace_range(start..end, "");
                    self.issue = None;
                }
            }
            KeyCode::Char(c)
                if !chord.mods.contains(KeyModifiers::CONTROL)
                    && matches!(field.kind, FieldKind::Text(_))
                    && field.allows_char(c) =>
            {
                let byte = byte_at(&field.value, self.edit_cursor);
                field.value.insert(byte, c);
                self.edit_cursor += 1;
                self.issue = None;
            }
            _ => {}
        }
        FormOutcome::None
    }

    fn validate_all(&self) -> Result<(), (usize, FieldIssue)> {
        for (index, field) in self.fields.iter().enumerate() {
            if let Err(issue) = field.validate() {
                return Err((index, issue));
            }
        }
        Ok(())
    }

    fn collect(&self) -> Vec<(String, String)> {
        self.fields
            .iter()
            .map(|f| (f.key.clone(), f.value.clone()))
            .collect()
    }

    fn next(&mut self) {
        self.move_visible(1);
    }

    fn prev(&mut self) {
        self.move_visible(-1);
    }

    fn move_visible(&mut self, delta: isize) {
        let visible = self.visible_indices();
        let n = visible.len();
        if n == 0 {
            return;
        }
        let pos = visible
            .iter()
            .position(|&index| index == self.selected)
            .unwrap_or(0);
        let next = (pos.cast_signed() + delta)
            .rem_euclid(n.cast_signed())
            .cast_unsigned();
        self.selected = visible[next];
        self.issue = None;
    }
}

/// 字符下标 → 字节下标（越界时钳到字符串末尾）
fn byte_at(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}

/// 选择字段循环切换取值
fn cycle_choice(field: &mut Field, delta: isize) {
    let options = match &field.kind {
        FieldKind::Choice(options) => options.clone(),
        FieldKind::Text(_) | FieldKind::Dynamic => return,
    };
    if options.is_empty() {
        return;
    }
    let idx = options
        .iter()
        .position(|option| option.value == field.value)
        .unwrap_or(0);
    let n = options.len().cast_signed();
    let next = (idx.cast_signed() + delta).rem_euclid(n).cast_unsigned();
    field.value.clone_from(&options[next].value);
}

/// 分页信息（仅远端分页列表使用）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PickerPagination {
    /// 当前页（0 起）
    pub(crate) page: usize,
    /// 每页条数
    pub(crate) page_size: usize,
    /// 匹配总数
    pub(crate) total: u64,
}

/// 列表末尾的分页导航项
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PickerPageNav {
    /// 上一页（目标页）
    Prev(usize),
    /// 下一页（目标页）
    Next(usize),
}

/// 列表选择浮层：顶部过滤输入 + 可滚动列表，可显示「加载中」
pub(crate) struct Picker {
    /// 标题
    pub(crate) title: String,
    /// 全部候选项
    pub(crate) items: Vec<String>,
    /// 顶部过滤输入
    filter: Filter,
    /// 当前选中下标（相对过滤后的列表 + 末尾分页项）
    pub(crate) selected: usize,
    /// 是否正在加载候选项
    pub(crate) loading: bool,
    /// 加载失败原因
    pub(crate) error: Option<String>,
    /// 过滤框非空时回车改为触发远端搜索（整合包等需要联网检索的列表）
    pub(crate) search_on_enter: bool,
    /// 远端分页信息（`None` = 非分页列表）
    pagination: Option<PickerPagination>,
    /// 列表滚动视口
    pub(crate) scroll: super::widgets::ListScrollState,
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
    /// 跳转到分页列表的某一页
    Page(usize),
}

impl Picker {
    /// 新建（默认选中第一项）
    pub(crate) fn new(title: impl Into<String>, items: Vec<String>) -> Self {
        Self {
            title: title.into(),
            items,
            filter: Filter::new(),
            selected: 0,
            loading: false,
            error: None,
            search_on_enter: false,
            pagination: None,
            scroll: super::widgets::ListScrollState::new(),
        }
    }

    /// 进入加载态（清空旧列表，保留标题可改）
    pub(crate) fn begin_loading(&mut self, title: impl Into<String>) {
        self.title = title.into();
        self.items.clear();
        self.filter.reset();
        self.selected = 0;
        self.loading = true;
        self.error = None;
        self.pagination = None;
    }

    /// 加载完成，填入候选项
    pub(crate) fn set_items(&mut self, items: Vec<String>) {
        self.items = items;
        self.filter.reset();
        self.selected = 0;
        self.loading = false;
        self.error = None;
        self.pagination = None;
    }

    /// 加载完成，填入分页候选项
    pub(crate) fn set_paginated_items(
        &mut self,
        items: Vec<String>,
        page: usize,
        page_size: usize,
        total: u64,
    ) {
        self.items = items;
        self.filter.reset();
        self.selected = 0;
        self.loading = false;
        self.error = None;
        self.pagination = Some(PickerPagination {
            page,
            page_size: page_size.max(1),
            total,
        });
    }

    /// 列表末尾的分页导航项（上一页在前、下一页在后）
    pub(crate) fn page_nav(&self) -> Vec<PickerPageNav> {
        let Some(pagination) = self.pagination else {
            return Vec::new();
        };
        let mut nav = Vec::new();
        if pagination.page > 0 {
            nav.push(PickerPageNav::Prev(pagination.page - 1));
        }
        let consumed = (pagination.page as u64 + 1).saturating_mul(pagination.page_size as u64);
        if consumed < pagination.total {
            nav.push(PickerPageNav::Next(pagination.page + 1));
        }
        nav
    }

    /// 列表总行数（过滤后的候选项 + 分页导航项）
    pub(crate) fn row_count(&self) -> usize {
        self.filtered().len() + self.page_nav().len()
    }

    /// 加载失败
    pub(crate) fn set_error(&mut self, message: impl Into<String>) {
        self.loading = false;
        self.error = Some(message.into());
    }

    /// 顶部过滤输入
    pub(crate) fn filter(&self) -> &Filter {
        &self.filter
    }

    /// 聚焦顶部过滤输入
    pub(crate) fn begin_filter(&mut self) {
        if !self.loading {
            self.filter.focus();
        }
    }

    /// 过滤后的候选项
    pub(crate) fn filtered(&self) -> Vec<&String> {
        let needle = self.filter.needle_lower();
        if needle.is_empty() {
            self.items.iter().collect()
        } else {
            self.items
                .iter()
                .filter(|item| Filter::matches_lower(&needle, &[item.as_str()]))
                .collect()
        }
    }

    /// 处理按键
    pub(crate) fn handle(&mut self, chord: Chord) -> PickerOutcome {
        if self.loading {
            return match chord.code {
                KeyCode::Esc | KeyCode::Char('n' | 'N') => PickerOutcome::Cancel,
                _ => PickerOutcome::None,
            };
        }
        if self.filter.focused() {
            return match self.filter.handle_focused(chord) {
                FilterOutcome::NotHandled => match chord.code {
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
                        self.selected = self.row_count().saturating_sub(1);
                        PickerOutcome::None
                    }
                    KeyCode::PageUp | KeyCode::Char('[') => self.page_outcome(-1),
                    KeyCode::PageDown | KeyCode::Char(']') => self.page_outcome(1),
                    _ => PickerOutcome::None,
                },
                FilterOutcome::Changed | FilterOutcome::Cancelled => {
                    self.selected = 0;
                    PickerOutcome::None
                }
                FilterOutcome::Handled => PickerOutcome::None,
                FilterOutcome::Confirmed => self.search_if_needed(),
            };
        }
        match chord.code {
            KeyCode::Esc => {
                if self.filter.is_empty() {
                    PickerOutcome::Cancel
                } else {
                    self.filter.clear();
                    self.selected = 0;
                    PickerOutcome::None
                }
            }
            KeyCode::Char('n' | 'N') => PickerOutcome::Cancel,
            KeyCode::Char('/') if !chord.mods.contains(KeyModifiers::CONTROL) => {
                self.filter.focus();
                PickerOutcome::None
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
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
                self.selected = self.row_count().saturating_sub(1);
                PickerOutcome::None
            }
            KeyCode::PageUp | KeyCode::Char('[') => self.page_outcome(-1),
            KeyCode::PageDown | KeyCode::Char(']') => self.page_outcome(1),
            KeyCode::Enter | KeyCode::Char('y' | 'Y') => {
                if let outcome @ PickerOutcome::Search(_) = self.search_if_needed() {
                    return outcome;
                }
                let filtered_len = self.filtered().len();
                if self.selected >= filtered_len {
                    let nav = self.page_nav();
                    return match nav.get(self.selected - filtered_len) {
                        Some(PickerPageNav::Prev(page) | PickerPageNav::Next(page)) => {
                            PickerOutcome::Page(*page)
                        }
                        None => PickerOutcome::None,
                    };
                }
                let chosen = self.filtered().get(self.selected).map(|s| (*s).clone());
                chosen.map_or(PickerOutcome::None, PickerOutcome::Choose)
            }
            _ => PickerOutcome::None,
        }
    }

    fn page_outcome(&self, delta: isize) -> PickerOutcome {
        let Some(pagination) = self.pagination else {
            return PickerOutcome::None;
        };
        let target = if delta < 0 {
            pagination.page.checked_sub(1)
        } else {
            pagination.page.checked_add(1)
        };
        let Some(page) = target else {
            return PickerOutcome::None;
        };
        let page_count = usize::try_from(
            pagination
                .total
                .div_ceil(pagination.page_size as u64)
                .max(1),
        )
        .unwrap_or(usize::MAX);
        let valid = if delta < 0 {
            page < pagination.page
        } else {
            page > pagination.page && page < page_count
        };
        if valid {
            PickerOutcome::Page(page)
        } else {
            PickerOutcome::None
        }
    }

    fn search_if_needed(&self) -> PickerOutcome {
        if self.search_on_enter {
            let keyword = self.filter.text().trim();
            if !keyword.is_empty() {
                return PickerOutcome::Search(keyword.to_owned());
            }
        }
        PickerOutcome::None
    }

    fn move_by(&mut self, delta: isize) {
        let n = self.row_count();
        if n == 0 {
            return;
        }
        if self.pagination.is_some() {
            // 分页列表（Modrinth 整合包搜索）首尾不循环：避免向下越过末尾或向上越过开头时跳走
            let max = n.cast_signed() - 1;
            self.selected = (self.selected.cast_signed() + delta)
                .clamp(0, max)
                .cast_unsigned();
        } else {
            let n = n.cast_signed();
            self.selected = (self.selected.cast_signed() + delta)
                .rem_euclid(n)
                .cast_unsigned();
        }
    }
}

/// 危险操作确认浮层
///
/// 普通确认用 `y` 通过、`n` 取消当前操作、`Esc` 关闭并取消全部操作；删除等
/// 需要输入确认文本（如服务器名）的用 [`Confirm::typed`]，只有输入完全一致
/// 才允许 `Enter` 确认，`Esc` 取消全部操作。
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
    /// 取消当前操作
    Cancel,
    /// 关闭弹窗并取消全部操作
    CancelAll,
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
            KeyCode::Esc => ConfirmOutcome::CancelAll,
            KeyCode::Enter if self.expect.is_some() => {
                if self.matched() {
                    ConfirmOutcome::Confirm
                } else {
                    ConfirmOutcome::None
                }
            }
            KeyCode::Backspace if self.expect.is_some() => {
                self.input.pop();
                ConfirmOutcome::None
            }
            KeyCode::Char('y' | 'Y') if self.expect.is_none() => ConfirmOutcome::Confirm,
            KeyCode::Char('n' | 'N') if self.expect.is_none() => ConfirmOutcome::Cancel,
            KeyCode::Char(c)
                if self.expect.is_some() && !chord.mods.contains(KeyModifiers::CONTROL) =>
            {
                self.input.push(c);
                ConfirmOutcome::None
            }
            _ => ConfirmOutcome::None,
        }
    }
}

/// 多选确认列表中的一项
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChecklistItem {
    /// 动作目标 id（通常是文件名）
    pub(crate) id: String,
    /// 主标题
    pub(crate) label: String,
    /// 次说明（依赖原因 / 摘要）
    pub(crate) detail: String,
}

/// 可多选、可滚动的确认列表
///
/// 用于「停用/移除/启用某个 Mod 会影响哪些 Mod」这类确认：默认全选，
/// `j`/`k` 或 `↑`/`↓` 移动，空格切换当前项，`a` 全选、`A`/`N` 全不选；
/// `y` 确认（只提交勾选项），`n` 取消当前操作，`Esc` 关闭弹窗并取消全部操作。
pub(crate) struct Checklist {
    /// 标题
    pub(crate) title: String,
    /// 说明文字
    pub(crate) message: String,
    /// 候选项
    pub(crate) items: Vec<ChecklistItem>,
    /// 当前光标所在项
    pub(crate) selected: usize,
    /// 已勾选的 id 集合
    pub(crate) checked: BTreeSet<String>,
    /// 列表滚动视口
    pub(crate) scroll: super::widgets::ListScrollState,
}

/// 多选确认列表的处理结果
pub(crate) enum ChecklistOutcome {
    /// 继续等待
    None,
    /// 取消当前操作
    Cancel,
    /// 关闭弹窗并取消全部操作
    CancelAll,
    /// 确认，携带按列表顺序勾选的 id
    Confirm(Vec<String>),
}

impl Checklist {
    /// 新建并默认勾选全部候选项
    pub(crate) fn new(
        title: impl Into<String>,
        message: impl Into<String>,
        items: Vec<ChecklistItem>,
    ) -> Self {
        let checked = items.iter().map(|item| item.id.clone()).collect();
        Self {
            title: title.into(),
            message: message.into(),
            items,
            selected: 0,
            checked,
            scroll: super::widgets::ListScrollState::new(),
        }
    }

    /// 当前勾选数量
    pub(crate) fn checked_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| self.checked.contains(&item.id))
            .count()
    }

    /// 某项是否已勾选
    pub(crate) fn is_checked(&self, id: &str) -> bool {
        self.checked.contains(id)
    }

    /// 按列表顺序返回已勾选的 id
    pub(crate) fn selected_ids(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|item| self.checked.contains(&item.id))
            .map(|item| item.id.clone())
            .collect()
    }

    /// 切换指定下标的勾选状态（鼠标点击行使用）
    pub(crate) fn toggle_at(&mut self, index: usize) {
        if let Some(item) = self.items.get(index) {
            let id = item.id.clone();
            if !self.checked.remove(&id) {
                self.checked.insert(id);
            }
        }
    }

    /// 处理按键
    pub(crate) fn handle(&mut self, chord: Chord) -> ChecklistOutcome {
        let n = self.items.len();
        match chord.code {
            KeyCode::Esc => return ChecklistOutcome::CancelAll,
            KeyCode::Char('n') => return ChecklistOutcome::Cancel,
            KeyCode::Char('y' | 'Y') => {
                return ChecklistOutcome::Confirm(self.selected_ids());
            }
            KeyCode::Up | KeyCode::Char('k') => self.move_cursor(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_cursor(1),
            KeyCode::PageUp => self.move_cursor(-10),
            KeyCode::PageDown => self.move_cursor(10),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = n.saturating_sub(1),
            KeyCode::Char(' ') => self.toggle_at(self.selected),
            KeyCode::Char('a') => {
                self.checked = self.items.iter().map(|item| item.id.clone()).collect();
            }
            KeyCode::Char('A' | 'N') => self.checked.clear(),
            _ => {}
        }
        ChecklistOutcome::None
    }

    fn move_cursor(&mut self, delta: isize) {
        let n = self.items.len();
        if n == 0 {
            return;
        }
        self.selected = (self.selected.cast_signed() + delta)
            .clamp(0, n.cast_signed() - 1)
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
                    vec![
                        ChoiceOption::new("true", "true"),
                        ChoiceOption::new("false", "false"),
                    ],
                ),
            ],
        )
    }

    fn ctrl(code: KeyCode) -> Chord {
        Chord {
            code,
            mods: KeyModifiers::CONTROL,
        }
    }

    #[test]
    fn form_lists_all_fields_and_navigates_with_jk() {
        let mut f = sample();
        assert_eq!(f.fields.len(), 2);
        f.handle(chord(KeyCode::Char('j')));
        assert_eq!(f.selected, 1);
        f.handle(chord(KeyCode::Char('k')));
        assert_eq!(f.selected, 0);
        f.handle(chord(KeyCode::Down));
        assert_eq!(f.selected, 1);
        f.handle(chord(KeyCode::Up));
        assert_eq!(f.selected, 0);
    }

    #[test]
    fn form_enter_edits_text_inline_and_y_submits() {
        let mut f = sample();
        // 浏览态直接输入无效
        f.handle(chord(KeyCode::Char('9')));
        assert_eq!(f.fields[0].value, "2048");
        // 回车进入编辑，直接改值，回车确认，y 提交
        assert!(matches!(f.handle(chord(KeyCode::Enter)), FormOutcome::None));
        assert!(f.is_editing());
        f.handle(chord(KeyCode::Backspace));
        f.handle(chord(KeyCode::Char('0')));
        assert_eq!(f.fields[0].value, "2040");
        f.handle(chord(KeyCode::Enter));
        assert!(!f.is_editing());
        match f.handle(chord(KeyCode::Char('y'))) {
            FormOutcome::Submit(pairs) => {
                assert_eq!(pairs[0], ("ram".to_owned(), "2040".to_owned()));
            }
            _ => panic!("expected submit"),
        }
    }

    #[test]
    fn form_ctrl_s_no_longer_submits_and_n_cancels() {
        let mut f = sample();
        assert!(matches!(
            f.handle(ctrl(KeyCode::Char('s'))),
            FormOutcome::None
        ));
        assert!(matches!(
            f.handle(chord(KeyCode::Char('S'))),
            FormOutcome::None
        ));
        assert!(matches!(
            f.handle(chord(KeyCode::Char('n'))),
            FormOutcome::Cancel
        ));
    }

    #[test]
    fn form_edit_escape_reverts_value_and_list_escape_cancels() {
        let mut f = sample();
        f.handle(chord(KeyCode::Enter));
        f.handle(chord(KeyCode::Backspace));
        assert_eq!(f.fields[0].value, "204");
        assert!(matches!(f.handle(chord(KeyCode::Esc)), FormOutcome::None));
        assert_eq!(f.fields[0].value, "2048");
        assert!(!f.is_editing());
        assert!(matches!(f.handle(chord(KeyCode::Esc)), FormOutcome::Cancel));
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
    fn form_choice_edits_with_arrows_after_enter() {
        let mut f = sample();
        f.selected = 1;
        // 浏览态左右不修改值
        f.handle(chord(KeyCode::Right));
        assert_eq!(f.fields[1].value, "true");
        f.handle(chord(KeyCode::Enter));
        f.handle(chord(KeyCode::Right));
        assert_eq!(f.fields[1].value, "false");
        f.handle(chord(KeyCode::Left));
        assert_eq!(f.fields[1].value, "true");
        f.handle(chord(KeyCode::Enter));
    }

    #[test]
    fn form_number_filters_input_and_validates_range() {
        let mut f = Form::new(
            "t",
            vec![Field::number("ram", "内存", "2048", 128, 1_048_576)],
        );
        f.handle(chord(KeyCode::Enter));
        // 删除原值
        for _ in 0..4 {
            f.handle(chord(KeyCode::Backspace));
        }
        // 字母 / 特殊字符被过滤
        for c in "12a!x".chars() {
            f.handle(chord(KeyCode::Char(c)));
        }
        assert_eq!(f.fields[0].value, "12");
        // 低于下限：确认失败并保持编辑态
        assert!(matches!(f.handle(chord(KeyCode::Enter)), FormOutcome::None));
        assert!(f.is_editing());
        assert_eq!(
            f.issue(),
            Some(FieldIssue::InvalidNumber {
                min: 128,
                max: 1_048_576
            })
        );
        // 修正到合法值
        f.handle(chord(KeyCode::Char('8')));
        assert!(matches!(f.handle(chord(KeyCode::Enter)), FormOutcome::None));
        assert!(!f.is_editing());
        assert!(f.issue().is_none());
        assert_eq!(f.fields[0].value, "128");
    }

    #[test]
    fn form_optional_field_allows_empty_and_submits_empty() {
        let mut f = Form::new(
            "t",
            vec![Field::number("ram", "内存", "2048", 128, 1_048_576).optional()],
        );
        f.handle(chord(KeyCode::Enter));
        for _ in 0..4 {
            f.handle(chord(KeyCode::Backspace));
        }
        assert!(matches!(f.handle(chord(KeyCode::Enter)), FormOutcome::None));
        assert!(!f.is_editing());
        match f.handle(chord(KeyCode::Char('y'))) {
            FormOutcome::Submit(pairs) => {
                assert_eq!(pairs, vec![("ram".to_owned(), String::new())]);
            }
            _ => panic!("expected submit"),
        }
    }

    #[test]
    fn form_choice_supports_hl_and_tab_switching() {
        let mut f = sample();
        f.selected = 1;
        f.handle(chord(KeyCode::Enter));
        assert!(f.is_editing());
        f.handle(chord(KeyCode::Char('h')));
        assert_eq!(f.fields[1].value, "false");
        f.handle(chord(KeyCode::Char('l')));
        assert_eq!(f.fields[1].value, "true");
        f.handle(chord(KeyCode::Tab));
        assert_eq!(f.fields[1].value, "false");
        f.handle(chord(KeyCode::BackTab));
        assert_eq!(f.fields[1].value, "true");
        f.handle(chord(KeyCode::Enter));
        assert!(!f.is_editing());
    }

    #[test]
    fn choice_cycles_internal_values_while_displaying_localized_labels() {
        let mut field = Field::choice(
            "kind",
            "备份类型",
            "incremental",
            vec![
                ChoiceOption::new("full", "全量"),
                ChoiceOption::new("incremental", "增量"),
            ],
        );
        assert_eq!(field.display_value(), "增量");
        assert_eq!(field.choice_value("全量"), Some("full"));
        cycle_choice(&mut field, 1);
        assert_eq!(field.value, "full");
        assert_eq!(field.display_value(), "全量");
        cycle_choice(&mut field, 1);
        assert_eq!(field.value, "incremental");
    }

    #[test]
    fn form_slash_focuses_filter_and_filters_fields_live() {
        let mut f = sample();
        f.handle(chord(KeyCode::Char('/')));
        assert!(f.filter().focused());
        for c in "自启".chars() {
            assert!(matches!(
                f.handle(chord(KeyCode::Char(c))),
                FormOutcome::None
            ));
        }
        assert_eq!(f.filter().text(), "自启");
        assert_eq!(f.visible_indices(), vec![1]);
        assert_eq!(f.selected, 1);
        // 过滤输入支持光标移动与中间编辑，实时重算可见字段
        f.handle(chord(KeyCode::Left));
        f.handle(chord(KeyCode::Char('x')));
        assert_eq!(f.filter().text(), "自x启");
        assert!(f.visible_indices().is_empty());
        f.handle(chord(KeyCode::Backspace));
        assert_eq!(f.filter().text(), "自启");
        assert_eq!(f.visible_indices(), vec![1]);
        assert_eq!(f.selected, 1);
        // Enter 回到字段浏览态并保留过滤词
        f.handle(chord(KeyCode::Enter));
        assert!(!f.filter().focused());
        assert_eq!(f.filter().text(), "自启");
        // Esc 在浏览态先清过滤，再按一次才取消表单
        assert!(matches!(f.handle(chord(KeyCode::Esc)), FormOutcome::None));
        assert_eq!(f.filter().text(), "");
        assert_eq!(f.visible_indices(), vec![0, 1]);
        assert!(matches!(f.handle(chord(KeyCode::Esc)), FormOutcome::Cancel));
    }

    #[test]
    fn form_filter_input_esc_clears_and_enter_confirms() {
        let mut f = sample();
        f.handle(chord(KeyCode::Char('/')));
        for c in "ram".chars() {
            f.handle(chord(KeyCode::Char(c)));
        }
        assert!(matches!(f.handle(chord(KeyCode::Esc)), FormOutcome::None));
        assert!(!f.filter().focused());
        assert_eq!(f.filter().text(), "");
        assert_eq!(f.visible_indices(), vec![0, 1]);
        assert_eq!(f.selected, 0);
    }

    #[test]
    fn form_filter_navigates_and_edits_visible_fields_only() {
        let mut f = Form::new(
            "t",
            vec![
                Field::text("server-name", "server-name", "survival"),
                Field::text("online-mode", "online-mode", "false"),
                Field::text("motd", "motd", "hello"),
            ],
        );
        f.handle(chord(KeyCode::Char('/')));
        // 大小写不敏感匹配键名 / 标签
        for c in "ONLINE".chars() {
            f.handle(chord(KeyCode::Char(c)));
        }
        assert_eq!(f.visible_indices(), vec![1]);
        assert_eq!(f.selected, 1);
        // 过滤态上下键只在可见字段间移动
        f.handle(chord(KeyCode::Down));
        assert_eq!(f.selected, 1);
        f.handle(chord(KeyCode::Enter));
        f.handle(chord(KeyCode::Enter));
        assert!(f.is_editing());
        assert_eq!(f.editing(), Some(1));
        for _ in 0.."false".len() {
            f.handle(chord(KeyCode::Backspace));
        }
        for c in "true".chars() {
            f.handle(chord(KeyCode::Char(c)));
        }
        f.handle(chord(KeyCode::Enter));
        assert!(!f.is_editing());
        assert_eq!(f.fields[1].value, "true");
        assert_eq!(f.fields[0].value, "survival");
        assert_eq!(f.fields[2].value, "hello");
    }

    #[test]
    fn form_filter_matches_values_and_no_match_ignores_enter() {
        let mut f = sample();
        f.handle(chord(KeyCode::Char('/')));
        for c in "2048".chars() {
            f.handle(chord(KeyCode::Char(c)));
        }
        assert_eq!(f.visible_indices(), vec![0]);
        assert_eq!(f.selected, 0);
        f.handle(chord(KeyCode::Esc));
        f.handle(chord(KeyCode::Char('/')));
        for c in "missing".chars() {
            f.handle(chord(KeyCode::Char(c)));
        }
        assert!(f.visible_indices().is_empty());
        f.handle(chord(KeyCode::Enter));
        assert!(matches!(f.handle(chord(KeyCode::Enter)), FormOutcome::None));
        assert!(!f.is_editing());
    }

    #[test]
    fn form_dynamic_or_large_choice_requests_list() {
        let mut dynamic = Form::new("t", vec![Field::dynamic("java-version", "Java", "")]);
        assert!(matches!(
            dynamic.handle(chord(KeyCode::Enter)),
            FormOutcome::OpenList { field: 0 }
        ));
        let options: Vec<ChoiceOption> = (8..=12)
            .map(|n| ChoiceOption::new(n.to_string(), n.to_string()))
            .collect();
        let mut large = Form::new("t", vec![Field::choice("major", "Java", "8", options)]);
        assert!(matches!(
            large.handle(chord(KeyCode::Enter)),
            FormOutcome::OpenList { field: 0 }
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
    fn picker_filters_after_slash() {
        let mut p = Picker::new("t", vec!["1.20.1".into(), "1.21.1".into()]);
        p.handle(chord(KeyCode::Char('/')));
        for c in "21".chars() {
            p.handle(chord(KeyCode::Char(c)));
        }
        assert_eq!(p.filter().text(), "21");
        let filtered = p.filtered();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0], "1.21.1");
    }

    #[test]
    fn picker_opens_unfocused_and_navigates_with_jk() {
        let mut p = Picker::new("t", vec!["alpha".into(), "beta".into()]);
        assert!(!p.filter().focused());
        p.handle(chord(KeyCode::Char('j')));
        assert_eq!(p.selected, 1);
        assert!(p.filter().is_empty());
        p.handle(chord(KeyCode::Char('k')));
        assert_eq!(p.selected, 0);
        p.handle(chord(KeyCode::Char('b')));
        assert!(p.filter().is_empty());
        p.handle(chord(KeyCode::Char('/')));
        assert!(p.filter().focused());
        p.handle(chord(KeyCode::Char('b')));
        assert_eq!(p.filter().text(), "b");
        assert_eq!(p.filtered().len(), 1);
        p.handle(chord(KeyCode::Enter));
        assert!(!p.filter().focused());
        assert_eq!(p.filter().text(), "b");
        assert!(matches!(p.handle(chord(KeyCode::Esc)), PickerOutcome::None));
        assert!(p.filter().is_empty());
        assert!(matches!(
            p.handle(chord(KeyCode::Esc)),
            PickerOutcome::Cancel
        ));
    }

    #[test]
    fn picker_search_on_enter_uses_filter_until_cleared() {
        let mut p = Picker::new("t", vec![]);
        p.search_on_enter = true;
        p.handle(chord(KeyCode::Char('/')));
        for c in "opt".chars() {
            p.handle(chord(KeyCode::Char(c)));
        }
        match p.handle(chord(KeyCode::Enter)) {
            PickerOutcome::Search(keyword) => assert_eq!(keyword, "opt"),
            _ => panic!("expected search"),
        }
        // 无输入时回车仍是选中（空列表 → None，不误触发搜索）
        p.filter.reset();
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
    fn picker_y_confirms_and_n_cancels() {
        let mut p = Picker::new("t", vec!["one".to_owned()]);
        match p.handle(chord(KeyCode::Char('y'))) {
            PickerOutcome::Choose(choice) => assert_eq!(choice, "one"),
            _ => panic!("expected choose"),
        }
        let mut p = Picker::new("t", vec!["one".to_owned()]);
        assert!(matches!(
            p.handle(chord(KeyCode::Char('n'))),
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
    fn picker_paginated_nav_rows_and_hotkeys() {
        let mut p = Picker::new("t", Vec::new());
        p.set_paginated_items(vec!["a".to_owned(), "b".to_owned()], 0, 2, 5);
        assert_eq!(p.page_nav(), vec![PickerPageNav::Next(1)]);
        // 分页列表首尾不循环
        p.handle(chord(KeyCode::Up));
        assert_eq!(p.selected, 0);
        p.handle(chord(KeyCode::End));
        p.handle(chord(KeyCode::Down));
        assert_eq!(p.selected, 2);
        assert!(matches!(
            p.handle(chord(KeyCode::PageDown)),
            PickerOutcome::Page(1)
        ));
        p.handle(chord(KeyCode::End));
        assert!(matches!(
            p.handle(chord(KeyCode::Enter)),
            PickerOutcome::Page(1)
        ));
        p.set_paginated_items(vec!["c".to_owned(), "d".to_owned()], 1, 2, 5);
        assert_eq!(
            p.page_nav(),
            vec![PickerPageNav::Prev(0), PickerPageNav::Next(2)]
        );
        p.handle(chord(KeyCode::End));
        p.handle(chord(KeyCode::Up));
        assert!(matches!(
            p.handle(chord(KeyCode::Enter)),
            PickerOutcome::Page(0)
        ));
        assert!(matches!(
            p.handle(chord(KeyCode::PageUp)),
            PickerOutcome::Page(0)
        ));
        p.set_paginated_items(vec!["e".to_owned()], 2, 2, 5);
        assert_eq!(p.page_nav(), vec![PickerPageNav::Prev(1)]);
        assert!(matches!(
            p.handle(chord(KeyCode::PageDown)),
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
            c.handle(chord(KeyCode::Enter)),
            ConfirmOutcome::None
        ));
        let mut c = Confirm::new("t", "m");
        assert!(matches!(
            c.handle(chord(KeyCode::Char('n'))),
            ConfirmOutcome::Cancel
        ));
        let mut c = Confirm::new("t", "m");
        assert!(matches!(
            c.handle(chord(KeyCode::Esc)),
            ConfirmOutcome::CancelAll
        ));
        let mut c = Confirm::new("t", "m");
        assert!(matches!(
            c.handle(ctrl(KeyCode::Char('s'))),
            ConfirmOutcome::None
        ));
    }

    #[test]
    fn checklist_space_toggles_and_y_confirms() {
        let mut list = Checklist::new(
            "t",
            "m",
            vec![ChecklistItem {
                id: "a".to_owned(),
                label: "A".to_owned(),
                detail: String::new(),
            }],
        );
        for code in [
            KeyCode::Char('x'),
            KeyCode::Char('h'),
            KeyCode::Char('l'),
            KeyCode::Enter,
        ] {
            assert!(matches!(list.handle(chord(code)), ChecklistOutcome::None));
        }
        assert_eq!(list.checked_count(), 1);
        assert!(matches!(
            list.handle(chord(KeyCode::Char(' '))),
            ChecklistOutcome::None
        ));
        assert!(list.selected_ids().is_empty());
        match list.handle(chord(KeyCode::Char('y'))) {
            ChecklistOutcome::Confirm(ids) => assert!(ids.is_empty()),
            _ => panic!("expected confirm"),
        }
        assert!(matches!(
            list.handle(chord(KeyCode::Char('n'))),
            ChecklistOutcome::Cancel
        ));
        assert!(matches!(
            list.handle(chord(KeyCode::Esc)),
            ChecklistOutcome::CancelAll
        ));
    }

    #[test]
    fn checklist_navigation_toggle_and_confirm() {
        let mut list = Checklist::new(
            "t",
            "m",
            vec![
                ChecklistItem {
                    id: "a".to_owned(),
                    label: "A".to_owned(),
                    detail: String::new(),
                },
                ChecklistItem {
                    id: "b".to_owned(),
                    label: "B".to_owned(),
                    detail: String::new(),
                },
            ],
        );
        assert_eq!(list.checked_count(), 2);
        assert!(matches!(
            list.handle(chord(KeyCode::Char(' '))),
            ChecklistOutcome::None
        ));
        assert!(!list.is_checked("a"));
        assert!(matches!(
            list.handle(chord(KeyCode::Char('j'))),
            ChecklistOutcome::None
        ));
        assert_eq!(list.selected, 1);
        assert!(matches!(
            list.handle(chord(KeyCode::Char(' '))),
            ChecklistOutcome::None
        ));
        assert_eq!(list.selected_ids(), Vec::<String>::new());
        assert!(matches!(
            list.handle(chord(KeyCode::Char('a'))),
            ChecklistOutcome::None
        ));
        assert_eq!(list.checked_count(), 2);
        assert!(matches!(
            list.handle(chord(KeyCode::Char('N'))),
            ChecklistOutcome::None
        ));
        assert_eq!(list.checked_count(), 0);
        assert!(matches!(
            list.handle(chord(KeyCode::Char('A'))),
            ChecklistOutcome::None
        ));
        assert_eq!(list.checked_count(), 0);
        assert!(matches!(
            list.handle(chord(KeyCode::Char(' '))),
            ChecklistOutcome::None
        ));
        assert_eq!(list.selected_ids(), vec!["b".to_owned()]);
        match list.handle(chord(KeyCode::Char('y'))) {
            ChecklistOutcome::Confirm(ids) => assert_eq!(ids, vec!["b".to_owned()]),
            _ => panic!("expected confirm"),
        }
        assert!(matches!(
            list.handle(chord(KeyCode::Char('n'))),
            ChecklistOutcome::Cancel
        ));
        assert!(matches!(
            list.handle(chord(KeyCode::Esc)),
            ChecklistOutcome::CancelAll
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
