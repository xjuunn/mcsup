//! 点击与鼠标事件处理

use super::{Action, App, Chord, ClickTarget, KeyCode, KeyModifiers, Modal, Mode, Pane, keys, u};
use crate::tui::tab::Tab;

impl App {
    /// 处理一次命中后的点击目标（坐标 → 语义动作由 UI 层 `HitMap` 解析）
    #[allow(clippy::too_many_lines)]
    pub(crate) fn handle_click(&mut self, target: ClickTarget) {
        // Space 菜单打开时，点击菜单项执行动作或进入子菜单；点击其他任何位置只关闭菜单，
        // 不触发被菜单覆盖的底层元素，避免误触。
        if self.space_menu_open() {
            if let ClickTarget::Key(chord) = target {
                self.prefix.push(chord);
                return;
            }
            self.prefix.clear();
            if let ClickTarget::MenuAction(action) = target {
                self.apply(action);
            }
            return;
        }
        // 在输入 / 搜索态点击其他区域时先回到 Normal，避免焦点与输入态错位
        if matches!(self.mode, Mode::Insert | Mode::Search)
            && !matches!(
                target,
                ClickTarget::Enter
                    | ClickTarget::Escape
                    | ClickTarget::Action(Action::FocusInput)
                    | ClickTarget::PageFilter
            )
        {
            if self.mode == Mode::Search {
                self.filter.blur();
            }
            self.mode = Mode::Normal;
        }
        match target {
            ClickTarget::Action(action) | ClickTarget::MenuAction(action) => self.apply(action),
            ClickTarget::OpenMenu => {
                if matches!(self.mode, Mode::Normal | Mode::Select) && self.prefix.is_empty() {
                    self.prefix.push(keys::SPACE);
                }
            }
            ClickTarget::SelectServer(index) => {
                if self.tab == Tab::Backups {
                    self.backup_pane = super::BackupPane::Servers;
                    self.select_backup_server(index);
                } else if index < self.view.servers.len() {
                    if self.view.selected != index {
                        self.record_jump();
                        self.set_selected_server(index);
                    }
                    self.pane = Pane::List;
                }
            }
            ClickTarget::SelectRow(index) => {
                if self.tab == Tab::Backups {
                    if index < self.backup_rows.len() {
                        if self.backup_selected != index {
                            self.record_jump();
                            self.backup_selected = index;
                        }
                        self.backup_pane = super::BackupPane::Snapshots;
                    }
                } else if index < self.tab_rows.len() {
                    if self.row_selected != index {
                        self.record_jump();
                        self.row_selected = index;
                    }
                    if self.tab == Tab::Mods && self.mode == Mode::Select {
                        self.toggle_selection();
                    }
                }
            }
            ClickTarget::ModView(view) => self.set_mod_view(view),
            ClickTarget::ResourceChoose(index) => {
                if let Some(Modal::ServerResources { server, .. }) = self.modal.take() {
                    if let Some(resource) =
                        crate::tui::model::ServerResource::ALL.get(index).copied()
                    {
                        self.choose_server_resource(server, resource);
                    } else {
                        self.modal = Some(Modal::ServerResources {
                            server,
                            selected: index,
                        });
                    }
                }
            }
            ClickTarget::PickerChoose(index) => self.picker_choose(index),
            ClickTarget::PickerPage(page) => {
                if let Some(Modal::Picker { picker, purpose }) = self.modal.take() {
                    self.on_picker_page(picker, purpose, page);
                }
            }
            ClickTarget::BackupToggle(index) => {
                if self.tab == Tab::Backups
                    && self.backup_pane == super::BackupPane::Snapshots
                    && let Some(id) = self
                        .backup_rows
                        .get(index)
                        .map(|snap| snap.id.as_str().to_owned())
                {
                    self.backup_selected = index;
                    self.mode = Mode::Select;
                    if !self.backup_selection.remove(&id) {
                        self.backup_selection.insert(id);
                    }
                }
            }
            ClickTarget::ChecklistRow(index) => {
                if let Some(Modal::Checklist { checklist, .. }) = self.modal.as_mut()
                    && index < checklist.items.len()
                {
                    checklist.selected = index;
                    checklist.toggle_at(index);
                }
            }
            ClickTarget::FormRow(index) => {
                if let Some(Modal::Form { form, .. }) = self.modal.as_mut() {
                    form.select(index);
                }
            }
            ClickTarget::FormFilter => {
                if let Some(Modal::Form { form, .. }) = self.modal.as_mut() {
                    form.begin_filter();
                }
            }
            ClickTarget::PickerFilter => {
                if let Some(Modal::Picker { picker, .. }) = self.modal.as_mut() {
                    picker.begin_filter();
                }
            }
            ClickTarget::PageFilter => {
                if self.tab != Tab::Help {
                    self.filter.focus();
                    self.mode = Mode::Search;
                }
            }
            ClickTarget::Enter => self.handle_chord(Chord {
                code: KeyCode::Enter,
                mods: KeyModifiers::NONE,
            }),
            ClickTarget::Escape => self.handle_chord(Chord {
                code: KeyCode::Esc,
                mods: KeyModifiers::NONE,
            }),
            ClickTarget::Key(chord) => self.handle_chord(chord),
            ClickTarget::DismissNotice => {
                if let Some(notice) = self.notice.active() {
                    let key = notice.key.clone();
                    self.notice.clear(&key);
                }
            }
        }
    }

    /// 双击：列表行执行激活（服务器行打开控制台输入），其余按单击处理
    pub(crate) fn handle_double_click(&mut self, target: ClickTarget) {
        match target {
            ClickTarget::SelectServer(index) => {
                self.handle_click(target);
                if self.view.selected == index {
                    self.on_confirm();
                }
            }
            ClickTarget::FormRow(index) => {
                if let Some(Modal::Form { form, .. }) = self.modal.as_mut() {
                    form.select(index);
                }
                self.handle_chord(Chord {
                    code: KeyCode::Enter,
                    mods: KeyModifiers::NONE,
                });
            }
            _ => self.handle_click(target),
        }
    }

    /// 选择器弹窗点击某一项：选中并直接应用该项（即使开启回车检索）
    pub(super) fn picker_choose(&mut self, index: usize) {
        let Some(Modal::Picker {
            mut picker,
            purpose,
        }) = self.modal.take()
        else {
            return;
        };
        let chosen = picker.filtered().get(index).map(|item| (*item).clone());
        let Some(choice) = chosen else {
            self.modal = Some(Modal::Picker { picker, purpose });
            return;
        };
        picker.selected = index;
        self.on_pick(picker, purpose, choice);
    }

    /// 处理鼠标事件：仅消费滚轮用于 TUI 内部滚动
    ///
    /// TUI 已启用鼠标捕获（见 `run::setup`），终端不再自行滚动缓冲区，因此
    /// 滚轮只在这里转换成「滚动某个滚动区」。当前支持：信息浮层正文、控制台
    /// 日志。其他鼠标事件（点击 / 移动）一律忽略——不消费会让某些终端把滚轮
    /// 交回终端翻历史。
    pub(crate) fn handle_mouse(&mut self, mouse: crossterm::event::MouseEvent) {
        use crossterm::event::MouseEventKind;
        // 每格滚动行数：一次滚轮步进滚 3 行，手感接近常见分页器
        const STEP: isize = 3;
        match mouse.kind {
            MouseEventKind::ScrollUp => self.scroll_active(-STEP),
            MouseEventKind::ScrollDown => self.scroll_active(STEP),
            // 点击 / 移动 / 拖拽暂不处理
            _ => {}
        }
    }

    /// 把滚轮增量作用到当前「可滚动区域」
    ///
    /// 优先级：打开的模态（信息浮层正文）> 控制台面板。向上（负增量）看更早的
    /// 内容，向下（正增量）回到更新的内容。
    pub(super) fn scroll_active(&mut self, delta: isize) {
        // 信息浮层：滚其正文（u16 偏移）
        if let Some(Modal::Info {
            title,
            body,
            scroll,
        }) = self.modal.take()
        {
            let step = u16::try_from(delta.unsigned_abs()).unwrap_or(u16::MAX);
            let next = if delta < 0 {
                scroll.saturating_add(step)
            } else {
                scroll.saturating_sub(step)
            };
            self.modal = Some(Modal::Info {
                title,
                body,
                scroll: next,
            });
            return;
        }
        // 其他模态打开时不滚动底层内容，避免误操作
        if self.modal.is_some() {
            return;
        }
        // 控制台：仅当控制台为可见/聚焦区时才吞滚轮（列表页滚轮不动作）
        if self.pane == Pane::Console {
            let sc = &mut self.console_scroll;
            if delta < 0 {
                sc.scroll_up(u(-delta));
            } else {
                sc.scroll_down(u(delta));
            }
        }
    }
}
