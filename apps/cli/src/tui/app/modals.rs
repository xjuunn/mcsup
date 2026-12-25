//! 模态 / 表单 / 选择器流程与提交

use super::{
    App, ChoiceItem, Confirm, Form, FormPurpose, MOD_FIX_BY_LOG, Modal, Pending, Picker,
    PickerPurpose, PluginVerb, RemoveChoice, SuspendedForm, Tab, label_choices, pick,
};
use crate::locale::Lang;
use crate::tui::keys::Mode;
use std::fmt::Write as _;

/// 整合包搜索每页条数
const MODPACK_PAGE_SIZE: usize = 20;

/// 可选字段在选择列表中提供的「不设置」文案
fn unset_label(lang: Lang) -> String {
    pick(lang, "不设置", "unset")
}

impl App {
    /// 打开选中服务器的设置表单
    pub(super) fn open_settings(&mut self) {
        let Some(name) = self.view.current().map(|s| s.name.clone()) else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        match self.source.settings_form(&name) {
            Ok(fields) => {
                self.modal = Some(Modal::Form {
                    form: Form::new(
                        pick(
                            self.lang,
                            format!("服务设置 · {name}"),
                            format!("Server settings · {name}"),
                        ),
                        fields,
                    ),
                    purpose: FormPurpose::Settings,
                });
            }
            Err(err) => self.set_toast(err),
        }
    }

    /// 回车设置字段时打开选择列表：动态字段向数据源实时取选项，静态长选项直接用字段选项
    pub(super) fn open_form_field_list(&mut self, form: Form, purpose: FormPurpose, field: usize) {
        let Some(spec) = form.field(field) else {
            self.modal = Some(Modal::Form { form, purpose });
            return;
        };
        let key = spec.key.clone();
        let label = spec.label.clone();
        let current = spec.display_value().to_owned();
        let optional = spec.is_optional();
        let mut options = match &spec.kind {
            crate::tui::form::FieldKind::Choice(options) => {
                options.iter().map(|option| option.label.clone()).collect()
            }
            crate::tui::form::FieldKind::Dynamic => match self.source.field_choices(&key) {
                Ok(options) => options,
                Err(err) => {
                    self.modal = Some(Modal::Form { form, purpose });
                    self.set_toast(err);
                    return;
                }
            },
            crate::tui::form::FieldKind::Text(_) => {
                self.modal = Some(Modal::Form { form, purpose });
                return;
            }
        };
        if optional {
            options.insert(0, unset_label(self.lang));
        }
        if options.is_empty() {
            self.modal = Some(Modal::Form { form, purpose });
            self.set_toast(pick(
                self.lang,
                format!("{label} 没有可选项"),
                format!("no options available for {label}"),
            ));
            return;
        }
        let title = pick(
            self.lang,
            format!("{} · {label}", form.title),
            format!("{} · {label}", form.title),
        );
        let mut picker = Picker::new(title, options);
        if let Some(pos) = picker.items.iter().position(|item| item == &current) {
            picker.selected = pos;
        }
        self.suspended_form = Some(SuspendedForm { form, purpose });
        self.modal = Some(Modal::Picker {
            picker,
            purpose: PickerPurpose::FormField { field },
        });
    }

    /// 打开只读文本信息浮层
    pub(super) fn open_info(&mut self, title: impl Into<String>, body: impl Into<String>) {
        self.modal = Some(Modal::Info {
            title: title.into(),
            body: body.into(),
            scroll: 0,
        });
    }

    /// 打开确认浮层
    pub(super) fn open_confirm(&mut self, dialog: Confirm, pending: Pending) {
        self.modal = Some(Modal::Confirm { dialog, pending });
    }

    /// 打开 Java 安装表单
    pub(super) fn open_java_install(&mut self) {
        use crate::tui::form::{ChoiceOption, Field};
        let fields = vec![
            Field::dynamic(
                "major",
                pick(self.lang, "Java 大版本", "Java major version"),
                "21",
            ),
            Field::choice(
                "package",
                pick(self.lang, "包类型", "package type"),
                "jdk",
                vec![
                    ChoiceOption::new("jdk", "JDK"),
                    ChoiceOption::new("jre", "JRE"),
                ],
            ),
        ];
        self.modal = Some(Modal::Form {
            form: Form::new(pick(self.lang, "安装 Java", "Install Java"), fields),
            purpose: FormPurpose::JavaInstall,
        });
    }

    /// 打开建服表单
    pub(super) fn open_server_create(&mut self) {
        self.reset_create_state();
        match self.source.workspace_choices() {
            Ok(choices) if choices.len() > 1 => {
                let (labels, items) = label_choices(choices);
                self.pending_choices = items;
                self.modal = Some(Modal::Picker {
                    picker: Picker::new(pick(self.lang, "选择工作区", "Choose workspace"), labels),
                    purpose: PickerPurpose::CreateWorkspace,
                });
            }
            Ok(mut choices) if choices.len() == 1 => {
                self.create_workspace = Some(choices.remove(0).id);
                self.open_variant_picker();
            }
            _ => self.open_variant_picker(),
        }
    }

    /// 选定工作区后选择服务端变体
    fn open_variant_picker(&mut self) {
        let variants = self
            .source
            .variant_choices_for(self.create_workspace.as_deref());
        if variants.is_empty() {
            self.set_toast(pick(
                self.lang,
                "没有可用的服务端变体",
                "no server variants available",
            ));
            return;
        }
        self.modal = Some(Modal::Picker {
            picker: Picker::new(pick(self.lang, "选择变体", "Choose variant"), variants),
            purpose: PickerPurpose::CreateVariant,
        });
    }

    /// 删除当前选中服务器：先选是否连磁盘数据一起删
    pub(super) fn open_remove_selected(&mut self) {
        let Some(name) = self.view.current().map(|s| s.name.clone()) else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        self.open_remove_server(name);
    }

    /// 打开删除服务器：先选是否连磁盘数据一起删
    pub(super) fn open_remove_server(&mut self, name: String) {
        self.reset_create_state();
        self.modal = Some(Modal::Picker {
            picker: Picker::new(
                pick(
                    self.lang,
                    format!("删除服务器 · {name}"),
                    format!("Remove server · {name}"),
                ),
                vec![
                    RemoveChoice::Unregister.label(self.lang).to_owned(),
                    RemoveChoice::Purge.label(self.lang).to_owned(),
                ],
            ),
            purpose: PickerPurpose::RemoveServer { name },
        });
    }

    /// 清空建服 / 选择器中间状态
    pub(super) fn reset_create_state(&mut self) {
        self.create_workspace = None;
        self.create_modpack_keyword = None;
        self.create_variant = None;
        self.create_version = None;
        self.create_source = None;
        self.create_modpack_project = None;
        self.create_modpack_title = None;
        self.pending_choices.clear();
    }

    /// 按展示标签取回候选项（选择器只回传标签）
    pub(super) fn take_choice(&self, label: &str) -> Option<ChoiceItem> {
        self.pending_choices
            .iter()
            .find(|item| item.label == label)
            .cloned()
    }

    /// 选择器选中：按步骤推进建服 / 删除向导
    #[allow(clippy::too_many_lines)] // 向导各步骤的集中转移表
    pub(super) fn on_pick(&mut self, mut picker: Picker, purpose: PickerPurpose, choice: String) {
        match purpose {
            PickerPurpose::CreateWorkspace => {
                let Some(item) = self.take_choice(&choice) else {
                    self.set_toast(pick(self.lang, "无效选择", "invalid choice"));
                    return;
                };
                self.create_workspace = Some(item.id);
                self.pending_choices.clear();
                self.open_variant_picker();
            }
            PickerPurpose::CreateVariant => {
                if let Some(source) = self
                    .source
                    .modpack_source_of_for(self.create_workspace.as_deref(), &choice)
                {
                    // 整合包：原地转入整合包搜索，选中项目后再拉版本
                    self.create_variant = Some(choice.clone());
                    self.create_source = Some(source.clone());
                    self.create_modpack_keyword = None;
                    self.pending_choices.clear();
                    picker.begin_loading(pick(
                        self.lang,
                        format!("搜索「{choice}」整合包"),
                        format!("Search modpacks \"{choice}\""),
                    ));
                    picker.search_on_enter = true;
                    self.modal = Some(Modal::Picker {
                        picker,
                        purpose: PickerPurpose::CreateModpackProject,
                    });
                    self.source
                        .request_modpacks(&source, None, 0, MODPACK_PAGE_SIZE);
                } else {
                    // 普通变体：原地切到「加载中」，版本就绪后在同一个弹窗里显示
                    self.create_variant = Some(choice.clone());
                    picker.begin_loading(pick(
                        self.lang,
                        format!("选择 {choice} 版本"),
                        format!("Choose {choice} version"),
                    ));
                    self.modal = Some(Modal::Picker {
                        picker,
                        purpose: PickerPurpose::CreateVersion,
                    });
                    self.source
                        .request_versions_for(self.create_workspace.as_deref(), &choice);
                }
            }
            PickerPurpose::CreateVersion => {
                self.create_version = Some(choice);
                self.open_create_name_form();
            }
            PickerPurpose::CreateModpackProject => {
                let Some(item) = self.take_choice(&choice) else {
                    self.set_toast(pick(self.lang, "无效选择", "invalid choice"));
                    return;
                };
                let Some(source) = self.create_source.clone() else {
                    self.set_toast(pick(
                        self.lang,
                        "整合包来源丢失，请重新创建",
                        "modpack source lost; recreate it",
                    ));
                    return;
                };
                self.create_modpack_project = Some(item.id.clone());
                self.create_modpack_title = Some(item.label.clone());
                self.pending_choices.clear();
                picker.begin_loading(pick(
                    self.lang,
                    format!("选择「{}」版本", item.label),
                    format!("Choose a version of \"{}\"", item.label),
                ));
                picker.search_on_enter = false;
                self.modal = Some(Modal::Picker {
                    picker,
                    purpose: PickerPurpose::CreateModpackVersion,
                });
                self.source.request_modpack_versions(&source, &item.id);
            }
            PickerPurpose::CreateModpackVersion => {
                let Some(item) = self.take_choice(&choice) else {
                    self.set_toast(pick(self.lang, "无效选择", "invalid choice"));
                    return;
                };
                self.create_version = Some(item.id);
                self.open_create_name_form();
            }
            PickerPurpose::RemoveServer { name } => {
                let purge = choice == RemoveChoice::Purge.label(self.lang);
                let message = if purge {
                    pick(
                        self.lang,
                        "将永久删除所有存档、备份与磁盘数据，无法恢复；输入服务器名确认",
                        "this permanently deletes all worlds, backups and disk data and cannot be undone; type the server name to confirm",
                    )
                } else {
                    pick(
                        self.lang,
                        "将注销该服务器，磁盘数据保留；输入服务器名确认",
                        "this unregisters the server and keeps its disk data; type the server name to confirm",
                    )
                };
                self.open_confirm(
                    Confirm::typed(
                        pick(
                            self.lang,
                            format!("删除服务器 {name}"),
                            format!("Delete server {name}"),
                        ),
                        message,
                        name.clone(),
                    ),
                    Pending::RemoveServer { name, purge },
                );
            }
            PickerPurpose::ModFix { server } => {
                let from_log = choice == MOD_FIX_BY_LOG.get(self.lang);
                self.set_toast(pick(
                    self.lang,
                    format!("正在分析 {server} 的 Mod…"),
                    format!("analyzing mods of {server}…"),
                ));
                self.source.mod_fix_plan(&server, from_log);
            }
            PickerPurpose::PluginGrant { id } => {
                self.on_pick_capability(&choice, id, true);
            }
            PickerPurpose::PluginRevoke { id } => {
                self.on_pick_capability(&choice, id, false);
            }
            PickerPurpose::ConfigKey { unset } => self.on_pick_config_key(&choice, unset),
            PickerPurpose::WorkspaceUse => self.on_pick_workspace(&choice),
            PickerPurpose::WorkspaceRemove => {
                let Some(item) = self.take_choice(&choice) else {
                    self.set_toast(pick(self.lang, "无效选择", "invalid choice"));
                    return;
                };
                let labels = vec![
                    RemoveChoice::Unregister.label(self.lang).to_owned(),
                    RemoveChoice::Purge.label(self.lang).to_owned(),
                ];
                self.modal = Some(Modal::Picker {
                    picker: Picker::new(
                        pick(
                            self.lang,
                            format!("删除工作区 · {}", item.id),
                            format!("Remove workspace · {}", item.id),
                        ),
                        labels,
                    ),
                    purpose: PickerPurpose::WorkspaceRemoveMode { name: item.id },
                });
            }
            PickerPurpose::WorkspaceRemoveMode { name } => {
                let purge = choice == RemoveChoice::Purge.label(self.lang);
                let message = if purge {
                    pick(
                        self.lang,
                        "将注销工作区并永久删除其磁盘目录，无法恢复；输入工作区名称确认",
                        "this unregisters the workspace and permanently deletes its directory and cannot be undone; type the workspace name to confirm",
                    )
                } else {
                    pick(
                        self.lang,
                        "将注销该工作区，磁盘数据保留；输入工作区名称确认",
                        "this unregisters the workspace and keeps its disk data; type the workspace name to confirm",
                    )
                };
                self.open_confirm(
                    Confirm::typed(
                        pick(
                            self.lang,
                            format!("删除工作区 {name}"),
                            format!("Remove workspace {name}"),
                        ),
                        message,
                        name.clone(),
                    ),
                    Pending::WorkspaceRemove { name, purge },
                );
            }
            PickerPurpose::BackupRestoreTarget { server, snapshot } => {
                let in_place = pick(self.lang, "原地恢复", "restore in place");
                if choice == in_place {
                    self.open_confirm(
                        Confirm::typed(
                            pick(
                                self.lang,
                                format!("原地恢复快照 {snapshot}"),
                                format!("Restore snapshot {snapshot} in place"),
                            ),
                            pick(
                                self.lang,
                                "将覆盖当前服务器文件（服务器必须已停止）；输入快照 id 确认",
                                "this overwrites the current server files (server must be stopped); type the snapshot id to confirm",
                            ),
                            snapshot.clone(),
                        ),
                        Pending::Restore {
                            server,
                            snapshot,
                            target: mcsup::domain::backup::RestoreTarget::InPlace,
                        },
                    );
                } else {
                    self.open_backup_restore_new_form(&server, &snapshot);
                }
            }
            PickerPurpose::FormField { field } => {
                if let Some(mut suspended) = self.suspended_form.take() {
                    let value = if suspended
                        .form
                        .field(field)
                        .is_some_and(crate::tui::form::Field::is_optional)
                        && choice == unset_label(self.lang)
                    {
                        String::new()
                    } else {
                        suspended
                            .form
                            .field(field)
                            .and_then(|spec| spec.choice_value(&choice))
                            .map_or(choice, str::to_owned)
                    };
                    suspended.form.set_value(field, value);
                    suspended.form.select(field);
                    self.modal = Some(Modal::Form {
                        form: suspended.form,
                        purpose: suspended.purpose,
                    });
                }
            }
        }
    }

    /// 配置键选择：重置走确认，设置进入值表单
    pub(super) fn on_pick_config_key(&mut self, choice: &str, unset: bool) {
        let Some(item) = self.take_choice(choice) else {
            self.set_toast(pick(self.lang, "无效选择", "invalid choice"));
            return;
        };
        if unset {
            self.open_confirm(
                Confirm::new(
                    pick(
                        self.lang,
                        format!("重置配置项 {}", item.id),
                        format!("Reset config entry {}", item.id),
                    ),
                    pick(
                        self.lang,
                        "清除显式设置并恢复平台缺省？",
                        "clear the explicit setting and restore the platform default?",
                    ),
                ),
                Pending::ConfigUnset(item.id),
            );
            return;
        }
        let current = match self.source.config_value(&item.id) {
            Ok(value) => value,
            Err(err) => {
                self.set_toast(err);
                return;
            }
        };
        let label = pick(
            self.lang,
            format!("{} 的值", item.id),
            format!("value of {}", item.id),
        );
        let fields = vec![crate::tui::form::Field::text("value", &label, current)];
        self.modal = Some(Modal::Form {
            form: Form::new(
                pick(
                    self.lang,
                    format!("设置配置项 · {}", item.id),
                    format!("Set config entry · {}", item.id),
                ),
                fields,
            ),
            purpose: FormPurpose::ConfigSet { key: item.id },
        });
    }

    /// 工作区选择：切换当前工作区并重读视图
    pub(super) fn on_pick_workspace(&mut self, choice: &str) {
        let Some(item) = self.take_choice(choice) else {
            self.set_toast(pick(self.lang, "无效选择", "invalid choice"));
            return;
        };
        match self.source.workspace_use(&item.id) {
            Ok(msg) => {
                self.set_toast(msg);
                self.reload_workspace();
                self.reload_console();
                self.refresh_tab();
            }
            Err(err) => self.set_toast(err),
        }
    }

    /// 插件能力选择：授予 / 撤销前再确认一次
    pub(super) fn on_pick_capability(&mut self, choice: &str, id: String, grant: bool) {
        let Some(item) = self.take_choice(choice) else {
            self.set_toast(pick(self.lang, "无效选择", "invalid choice"));
            return;
        };
        if grant {
            self.open_confirm(
                Confirm::new(
                    pick(
                        self.lang,
                        format!("授予插件 {id} 能力"),
                        format!("Grant capability to plugin {id}"),
                    ),
                    pick(
                        self.lang,
                        format!("授予能力 {}？", item.label),
                        format!("grant capability {}?", item.label),
                    ),
                ),
                Pending::PluginGrant {
                    id,
                    caps: vec![item],
                },
            );
        } else {
            self.open_confirm(
                Confirm::new(
                    pick(
                        self.lang,
                        format!("撤销插件 {id} 能力"),
                        format!("Revoke capability from plugin {id}"),
                    ),
                    pick(
                        self.lang,
                        format!("撤销能力 {}？", item.label),
                        format!("revoke capability {}?", item.label),
                    ),
                ),
                Pending::PluginRevoke { id, cap: item.id },
            );
        }
    }

    /// 切到配置页
    pub(super) fn show_config(&mut self) {
        self.set_tab(Tab::Config);
        self.set_toast(pick(self.lang, "配置", "config"));
    }

    /// 整合包搜索框回车：用当前过滤文本重新检索
    pub(super) fn on_picker_search(
        &mut self,
        mut picker: Picker,
        purpose: PickerPurpose,
        keyword: &str,
    ) {
        match purpose {
            PickerPurpose::CreateModpackProject => {
                let Some(source) = self.create_source.clone() else {
                    self.set_toast(pick(
                        self.lang,
                        "整合包来源丢失，请重新创建",
                        "modpack source lost; recreate it",
                    ));
                    return;
                };
                self.pending_choices.clear();
                self.create_modpack_keyword = Some(keyword.to_owned());
                picker.begin_loading(pick(
                    self.lang,
                    format!("搜索「{keyword}」整合包"),
                    format!("Search modpacks \"{keyword}\""),
                ));
                self.modal = Some(Modal::Picker { picker, purpose });
                self.source
                    .request_modpacks(&source, Some(keyword), 0, MODPACK_PAGE_SIZE);
            }
            // 其余选择器不支持远端搜索：保持原样，不吞掉按键
            _ => self.modal = Some(Modal::Picker { picker, purpose }),
        }
    }

    /// 整合包搜索翻页：沿用当前关键词重新请求目标页
    pub(super) fn on_picker_page(
        &mut self,
        mut picker: Picker,
        purpose: PickerPurpose,
        page: usize,
    ) {
        match purpose {
            PickerPurpose::CreateModpackProject => {
                let Some(source) = self.create_source.clone() else {
                    self.set_toast(pick(
                        self.lang,
                        "整合包来源丢失，请重新创建",
                        "modpack source lost; recreate it",
                    ));
                    return;
                };
                self.pending_choices.clear();
                let title = picker.title.clone();
                picker.begin_loading(title);
                self.modal = Some(Modal::Picker { picker, purpose });
                let keyword = self.create_modpack_keyword.clone();
                self.source
                    .request_modpacks(&source, keyword.as_deref(), page, MODPACK_PAGE_SIZE);
            }
            _ => self.modal = Some(Modal::Picker { picker, purpose }),
        }
    }

    /// 版本列表就绪：就地更新仍处于加载态的版本选择弹窗
    pub(super) fn on_versions(
        &mut self,
        variant: &str,
        versions: Vec<String>,
        error: Option<String>,
    ) {
        if self.create_variant.as_deref() != Some(variant) || self.create_source.is_some() {
            return;
        }
        let Some(Modal::Picker { picker, .. }) = self.modal.as_mut() else {
            return;
        };
        if !picker.loading {
            return;
        }
        match error {
            Some(err) => picker.set_error(pick(
                self.lang,
                format!("加载失败：{err}"),
                format!("load failed: {err}"),
            )),
            None if versions.is_empty() => picker.set_error(pick(
                self.lang,
                format!("{variant} 暂无可用版本"),
                format!("no versions available for {variant}"),
            )),
            None => picker.set_items(versions),
        }
    }

    /// 整合包搜索结果就绪：就地填入仍处于加载态的项目选择弹窗
    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_modpacks(
        &mut self,
        source: &str,
        _keyword: Option<String>,
        page: usize,
        page_size: usize,
        total: u64,
        items: Vec<ChoiceItem>,
        error: Option<String>,
    ) {
        if self.create_source.as_deref() != Some(source) {
            return;
        }
        let Some(Modal::Picker { picker, purpose }) = self.modal.as_mut() else {
            return;
        };
        if !matches!(purpose, PickerPurpose::CreateModpackProject) || !picker.loading {
            return;
        }
        match error {
            Some(err) => picker.set_error(pick(
                self.lang,
                format!("搜索失败：{err}"),
                format!("search failed: {err}"),
            )),
            None if items.is_empty() => picker.set_error(pick(
                self.lang,
                "没有匹配的整合包，输入关键词后回车重试",
                "no matching modpacks; type a keyword and press Enter to retry",
            )),
            None => {
                let (labels, items) = label_choices(items);
                self.pending_choices = items;
                picker.set_paginated_items(labels, page, page_size, total);
            }
        }
    }

    /// 整合包版本列表就绪：就地填入版本选择弹窗
    pub(super) fn on_modpack_versions(
        &mut self,
        source: &str,
        project: &str,
        items: Vec<ChoiceItem>,
        error: Option<String>,
    ) {
        if self.create_source.as_deref() != Some(source)
            || self.create_modpack_project.as_deref() != Some(project)
        {
            return;
        }
        let Some(Modal::Picker { picker, purpose }) = self.modal.as_mut() else {
            return;
        };
        if !matches!(purpose, PickerPurpose::CreateModpackVersion) || !picker.loading {
            return;
        }
        match error {
            Some(err) => picker.set_error(pick(
                self.lang,
                format!("加载失败：{err}"),
                format!("load failed: {err}"),
            )),
            None if items.is_empty() => picker.set_error(pick(
                self.lang,
                "该整合包没有可用版本",
                "this modpack has no available versions",
            )),
            None => {
                let (labels, items) = label_choices(items);
                self.pending_choices = items;
                picker.set_items(labels);
            }
        }
    }

    /// Mod 修复计划就绪：展示摘要并请求确认
    pub(super) fn on_mod_fix_planned(
        &mut self,
        server: String,
        summary: &str,
        error: Option<String>,
    ) {
        if let Some(err) = error {
            self.set_toast(pick(
                self.lang,
                format!("分析失败：{err}"),
                format!("analysis failed: {err}"),
            ));
            return;
        }
        self.open_confirm(
            Confirm::new(
                pick(
                    self.lang,
                    format!("修复 Mod · {server}"),
                    format!("Fix mods · {server}"),
                ),
                pick(
                    self.lang,
                    format!("{summary}\n\n按此计划执行修复？"),
                    format!("{summary}\n\napply this fix plan?"),
                ),
            ),
            Pending::ModFixApply(server),
        );
    }

    /// Mod 添加计划就绪：展示摘要并请求确认
    pub(super) fn on_mod_add_planned(
        &mut self,
        server: String,
        summary: &str,
        error: Option<String>,
    ) {
        if let Some(err) = error {
            self.set_toast(pick(
                self.lang,
                format!("解析 Mod 失败：{err}"),
                format!("failed to resolve mod: {err}"),
            ));
            return;
        }
        self.open_confirm(
            Confirm::new(
                pick(
                    self.lang,
                    format!("添加 Mod · {server}"),
                    format!("Add mod · {server}"),
                ),
                pick(
                    self.lang,
                    format!("{summary}\n\n确认安装？"),
                    format!("{summary}\n\ninstall this mod?"),
                ),
            ),
            Pending::ModAddApply(server),
        );
    }

    /// Mod 更新计划就绪：展示摘要并请求确认
    pub(super) fn on_mod_update_planned(
        &mut self,
        server: String,
        summary: &str,
        error: Option<String>,
    ) {
        if let Some(err) = error {
            self.set_toast(pick(
                self.lang,
                format!("检查更新失败：{err}"),
                format!("update check failed: {err}"),
            ));
            return;
        }
        self.open_confirm(
            Confirm::new(
                pick(
                    self.lang,
                    format!("更新 Mod · {server}"),
                    format!("Update mods · {server}"),
                ),
                pick(
                    self.lang,
                    format!("{summary}\n\n按以上计划执行更新？"),
                    format!("{summary}\n\napply this update plan?"),
                ),
            ),
            Pending::ModUpdateApply(server),
        );
    }

    /// 插件安装 / 更新完成：有待授权能力时弹确认，否则提示
    pub(super) fn on_plugin_installed(
        &mut self,
        id: &str,
        version: &str,
        pending: Vec<ChoiceItem>,
        verb: PluginVerb,
        setup: bool,
        error: Option<String>,
    ) {
        if let Some(err) = error {
            self.set_toast(err);
            return;
        }
        let setup_toast = if setup {
            pick(
                self.lang,
                format!("；可运行 `mcsup plugin setup {id}` 补全配置"),
                format!("; run `mcsup plugin setup {id}` to finish configuration"),
            )
        } else {
            String::new()
        };
        if pending.is_empty() {
            let done = match verb {
                PluginVerb::Install => pick(
                    self.lang,
                    format!("已安装插件 {id} {version}{setup_toast}"),
                    format!("installed plugin {id} {version}{setup_toast}"),
                ),
                PluginVerb::Update => pick(
                    self.lang,
                    format!("已更新插件 {id} {version}{setup_toast}"),
                    format!("updated plugin {id} {version}{setup_toast}"),
                ),
            };
            self.set_toast(done);
            self.refresh_tab();
            return;
        }
        let lines: Vec<String> = pending
            .iter()
            .map(|item| format!("- {}", item.label))
            .collect();
        let setup_note = if setup {
            pick(
                self.lang,
                format!(
                    "\n\n注意：该插件声明了安装配置，授权后可用 `mcsup plugin setup {id}` 补全。"
                ),
                format!(
                    "\n\nnote: this plugin declares setup configuration; run `mcsup plugin setup {id}` after granting."
                ),
            )
        } else {
            String::new()
        };
        let message = pick(
            self.lang,
            format!(
                "插件 {id} {version} 申请以下权限：\n{}\n\n授予以上权限？{setup_note}",
                lines.join("\n")
            ),
            format!(
                "plugin {id} {version} requests the following permissions:\n{}\n\ngrant them?{setup_note}",
                lines.join("\n")
            ),
        );
        self.open_confirm(
            Confirm::new(
                pick(self.lang, "授予插件权限", "Grant plugin permissions"),
                message,
            ),
            Pending::PluginGrant {
                id: id.to_owned(),
                caps: pending,
            },
        );
    }

    /// 远端探测完成：展示指纹并请求确认
    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_remote_probed(
        &mut self,
        target: &str,
        name: &str,
        code: &str,
        read_only: bool,
        fingerprint: &str,
        server_name: &str,
        agent_version: &str,
        error: Option<String>,
    ) {
        if let Some(err) = error {
            self.set_toast(err);
            return;
        }
        let message = pick(
            self.lang,
            format!(
                "首次连接 {name}（{target}）\n对端：{server_name}（{agent_version}）\n指纹：{fingerprint}\n\n确认信任这台机器并配对？"
            ),
            format!(
                "first connection to {name} ({target})\npeer: {server_name} ({agent_version})\nfingerprint: {fingerprint}\n\ntrust this machine and pair?"
            ),
        );
        self.open_confirm(
            Confirm::new(
                pick(self.lang, "确认远端指纹", "Confirm remote fingerprint"),
                message,
            ),
            Pending::RemoteConnect {
                target: target.to_owned(),
                name: name.to_owned(),
                fingerprint: fingerprint.to_owned(),
                code: code.to_owned(),
                read_only,
            },
        );
    }

    /// 建服最后一步：输入名称
    pub(super) fn open_create_name_form(&mut self) {
        use crate::tui::form::Field;
        let fields = vec![Field::text(
            "name",
            pick(self.lang, "服务器名", "server name"),
            "",
        )];
        let title = self.create_modpack_title.as_deref().map_or(
            pick(self.lang, "新建服务器 · 命名", "Create server · Name"),
            |title| {
                pick(
                    self.lang,
                    format!("新建服务器 · {title}"),
                    format!("Create server · {title}"),
                )
            },
        );
        self.modal = Some(Modal::Form {
            form: Form::new(title, fields),
            purpose: FormPurpose::ServerCreate,
        });
    }

    /// 当前 `tab` 页选中行的动作目标 id
    pub(super) fn selected_id(&self, tab: Tab) -> Option<String> {
        if self.tab != tab {
            return None;
        }
        self.tab_rows
            .get(self.row_selected)
            .and_then(|r| r.id.clone())
    }

    /// 执行确认后的动作
    #[allow(clippy::too_many_lines)] // 确认动作的集中分派表
    pub(super) fn execute_pending(&mut self, pending: Pending) {
        match pending {
            Pending::DeletePrompt { server, snapshots } => {
                let count = snapshots.len();
                let title = if count == 1 {
                    pick(
                        self.lang,
                        format!("确认删除快照 {}", snapshots[0]),
                        format!("Confirm delete snapshot {}", snapshots[0]),
                    )
                } else {
                    pick(
                        self.lang,
                        format!("确认批量删除 {count} 份快照"),
                        format!("Confirm delete {count} snapshots"),
                    )
                };
                let body = if count == 1 {
                    pick(
                        self.lang,
                        format!(
                            "此操作不可撤销，将永久删除快照 {}。\n按 y 确认删除，按 n 取消。",
                            snapshots[0]
                        ),
                        format!(
                            "This cannot be undone; snapshot {} will be permanently deleted.\nPress y to delete, n to cancel.",
                            snapshots[0]
                        ),
                    )
                } else {
                    pick(
                        self.lang,
                        format!(
                            "此操作不可撤销，将永久删除 {count} 份快照。\n按 y 确认删除，按 n 取消。"
                        ),
                        format!(
                            "This cannot be undone; {count} snapshots will be permanently deleted.\nPress y to delete, n to cancel."
                        ),
                    )
                };
                self.open_confirm(
                    Confirm::new(title, body),
                    Pending::Delete { server, snapshots },
                );
            }
            Pending::Delete { server, snapshots } => {
                let count = snapshots.len();
                let toast = if count == 1 {
                    pick(
                        self.lang,
                        format!("删除快照 {}…", snapshots[0]),
                        format!("deleting snapshot {}…", snapshots[0]),
                    )
                } else {
                    pick(
                        self.lang,
                        format!("批量删除 {count} 份快照…"),
                        format!("deleting {count} snapshots…"),
                    )
                };
                self.set_toast(toast);
                self.backup_selection.clear();
                self.mode = Mode::Normal;
                self.source.backup_delete_many(&server, &snapshots);
            }
            Pending::Restore {
                server,
                snapshot,
                target,
            } => {
                self.set_toast(pick(
                    self.lang,
                    format!("恢复快照 {snapshot}…"),
                    format!("restoring snapshot {snapshot}…"),
                ));
                self.source.backup_restore(&server, &snapshot, target);
            }
            Pending::Prune { server, retention } => {
                self.set_toast(pick(self.lang, "清理中…", "pruning…"));
                self.source.backup_prune(&server, retention);
            }
            Pending::JavaUninstall(path) => {
                let result = self.source.java_uninstall(&path);
                self.finish_sync(result);
            }
            Pending::AcceptEula(name) => {
                self.handle_start(name, true);
            }
            Pending::RemoveServer { name, purge } => {
                match self.source.remove_server(&name, purge) {
                    Ok(msg) => {
                        self.set_toast(msg);
                        // 列表里已经少了一台，必须重读工作区而不是只刷新当前页
                        self.reload_workspace();
                        self.reload_console();
                        self.refresh_tab();
                    }
                    Err(err) => self.set_toast(err),
                }
            }
            Pending::ModFixApply(server) => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在执行 {server} 的修复…"),
                    format!("applying fix for {server}…"),
                ));
                self.source.mod_fix_apply(&server);
            }
            Pending::ModRemove { server, files } => {
                self.remove_mod_files(&server, &files);
            }
            Pending::ModUpdateApply(server) => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在更新 {server} 的 Mod…"),
                    format!("updating mods of {server}…"),
                ));
                self.source.mod_update_apply(&server);
            }
            Pending::PluginRemove(id) => {
                let result = self.source.plugin_remove(&id);
                self.finish_sync(result);
            }
            Pending::PluginRevoke { id, cap } => {
                let result = self.source.plugin_revoke(&id, &cap);
                self.finish_sync(result);
            }
            Pending::PluginRollback(id) => {
                let result = self.source.plugin_rollback(&id);
                self.finish_sync(result);
            }
            Pending::PluginUpdate(id) => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在更新插件 {id}…"),
                    format!("updating plugin {id}…"),
                ));
                self.source.plugin_update(&id);
            }
            Pending::PluginInstall(source) => {
                self.set_toast(pick(self.lang, "正在安装插件…", "installing plugin…"));
                self.source.plugin_install(&source);
            }
            Pending::PluginGrant { id, caps } => {
                let names: Vec<String> = caps.iter().map(|cap| cap.id.clone()).collect();
                let result = self.source.plugin_grant_all(&id, &names);
                self.finish_sync(result);
            }
            Pending::ConfigUnset(key) => {
                let result = self.source.config_unset(&key);
                self.finish_sync(result);
            }
            Pending::RemoteConnect {
                target,
                name,
                fingerprint,
                code,
                read_only,
            } => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在配对 {name}…"),
                    format!("pairing {name}…"),
                ));
                self.source
                    .remote_enroll(&target, &name, &fingerprint, &code, read_only);
            }
            Pending::WorkspaceRemove { name, purge } => {
                match self.source.workspace_remove(&name, purge) {
                    Ok(msg) => {
                        self.set_toast(msg);
                        self.reload_workspace();
                        self.reload_console();
                        self.refresh_tab();
                    }
                    Err(err) => self.set_toast(err),
                }
            }
            Pending::RemoteDisconnect(name) => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在断开 {name}…"),
                    format!("disconnecting {name}…"),
                ));
                self.source.remote_disconnect(&name);
            }
            Pending::ModAddApply(server) => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在安装 {server} 的 Mod…"),
                    format!("installing mods for {server}…"),
                ));
                self.source.mod_add_apply(&server);
            }
        }
    }

    /// 同步动作结果 → 提示并刷新当前页
    pub(super) fn finish_sync(&mut self, result: Result<String, String>) {
        match result {
            Ok(msg) => {
                self.set_toast(msg);
                self.refresh_tab();
            }
            Err(err) => self.set_toast(err),
        }
    }

    /// Mod 页同步动作结果 → 提示并重新拉取当前服务器的 Mod 列表
    pub(super) fn finish_mods(&mut self, result: Result<String, String>) {
        match result {
            Ok(msg) => {
                self.set_toast(msg);
                self.mod_selection.clear();
                if self.mode == Mode::Select {
                    self.mode = Mode::Normal;
                }
            }
            Err(err) => self.set_toast(err),
        }
        self.refresh_tab();
        if self.tab == Tab::Mods {
            self.request_mods();
        }
    }

    /// 提交添加 Mod 表单
    pub(super) fn submit_mod_add(&mut self, pairs: &[(String, String)]) {
        let Some(server) = self.action_server_name() else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.trim().to_owned())
                .unwrap_or_default()
        };
        let project = get("project");
        let version = get("version");
        if project.is_empty() {
            self.set_toast(pick(
                self.lang,
                "Mod 项目不能为空",
                "mod project cannot be empty",
            ));
            return;
        }
        self.set_toast(pick(
            self.lang,
            format!("正在解析 Mod {project}…"),
            format!("resolving mod {project}…"),
        ));
        self.source.mod_add_plan(&server, &project, &version);
    }

    /// 提交插件调用表单
    pub(super) fn submit_plugin_call(&mut self, id: &str, pairs: &[(String, String)]) {
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.trim().to_owned())
                .unwrap_or_default()
        };
        let op = get("op");
        let input = get("input");
        if op.is_empty() {
            self.set_toast(pick(
                self.lang,
                "操作名不能为空",
                "operation name cannot be empty",
            ));
            return;
        }
        self.set_toast(pick(
            self.lang,
            format!("正在调用插件 {id} · {op}…"),
            format!("calling plugin {id} · {op}…"),
        ));
        self.source.plugin_call(id, &op, &input);
    }

    /// 提交远端客户端撤销表单
    pub(super) fn submit_remote_revoke(&mut self, pairs: &[(String, String)]) {
        let client = pairs
            .iter()
            .find(|(k, _)| k == "client")
            .map(|(_, v)| v.trim().to_owned())
            .unwrap_or_default();
        if client.is_empty() {
            self.set_toast(pick(
                self.lang,
                "客户端标识不能为空",
                "client id cannot be empty",
            ));
            return;
        }
        self.set_toast(pick(
            self.lang,
            format!("正在撤销客户端 {client}…"),
            format!("revoking client {client}…"),
        ));
        self.source.remote_revoke(&client);
    }

    /// 提交设置表单
    pub(super) fn submit_settings(&mut self, pairs: &[(String, String)]) {
        let Some(name) = self.view.current().map(|s| s.name.clone()) else {
            return;
        };
        match self.source.apply_settings(&name, pairs) {
            Ok(msg) => {
                self.set_toast(msg);
                self.reload_workspace();
                self.refresh_tab();
            }
            Err(err) => self.set_toast(err),
        }
    }

    /// 提交 Java 安装表单
    pub(super) fn submit_java_install(&mut self, pairs: &[(String, String)]) {
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.trim().to_owned())
                .unwrap_or_default()
        };
        let major = get("major");
        let package = get("package");
        self.set_toast(pick(
            self.lang,
            format!("安装 Java {major}（{package}）…"),
            format!("installing Java {major} ({package})…"),
        ));
        self.source.java_install(&major, &package);
    }

    /// 提交建服表单
    pub(super) fn submit_server_create(&mut self, pairs: &[(String, String)]) {
        let name = pairs
            .iter()
            .find(|(k, _)| k == "name")
            .map(|(_, v)| v.trim().to_owned())
            .unwrap_or_default();
        if name.is_empty() {
            self.set_toast(pick(
                self.lang,
                "服务器名不能为空",
                "server name cannot be empty",
            ));
            // 保留在命名步骤，方便直接补填
            self.open_create_name_form();
            return;
        }
        let Some(variant) = self.create_variant.clone() else {
            self.set_toast(pick(self.lang, "未选择变体", "no variant selected"));
            return;
        };
        let Some(version) = self.create_version.clone() else {
            self.set_toast(pick(self.lang, "未选择版本", "no version selected"));
            return;
        };
        let source = self.create_source.clone();
        let project = self.create_modpack_project.clone();
        let workspace = self.create_workspace.clone();
        let title = self
            .create_modpack_title
            .clone()
            .unwrap_or_else(|| variant.clone());
        self.reset_create_state();
        if let (Some(source), Some(project)) = (source, project) {
            self.set_toast(pick(
                self.lang,
                format!("正在创建 {name}（{title} {version}）…"),
                format!("creating {name} ({title} {version})…"),
            ));
            self.source.server_create_modpack_in(
                workspace.as_deref(),
                &name,
                &source,
                &project,
                &version,
            );
        } else {
            self.set_toast(pick(
                self.lang,
                format!("正在创建 {name}（{variant} {version}）…"),
                format!("creating {name} ({variant} {version})…"),
            ));
            self.source
                .server_create_in(workspace.as_deref(), &name, &version, &variant);
        }
    }

    /// 提交远端连接表单：先探测，确认指纹后再配对
    pub(super) fn submit_remote_connect(&mut self, pairs: &[(String, String)]) {
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.trim().to_owned())
                .unwrap_or_default()
        };
        let target = get("target");
        let name = get("name");
        let code = get("code");
        let read_only = get("read_only").eq_ignore_ascii_case("true");
        if target.is_empty() {
            self.set_toast(pick(
                self.lang,
                "远端地址不能为空",
                "remote address cannot be empty",
            ));
            return;
        }
        if code.is_empty() && !target.contains('@') {
            self.set_toast(pick(
                self.lang,
                "配对码不能为空",
                "pairing code cannot be empty",
            ));
            return;
        }
        self.set_toast(pick(
            self.lang,
            format!("正在探测 {target}…"),
            format!("probing {target}…"),
        ));
        self.source.remote_probe(&target, &name, &code, read_only);
    }

    /// 提交插件安装表单：先确认来源，再后台安装
    pub(super) fn submit_plugin_install(&mut self, pairs: &[(String, String)]) {
        let source = pairs
            .iter()
            .find(|(k, _)| k == "source")
            .map(|(_, v)| v.trim().to_owned())
            .unwrap_or_default();
        if source.is_empty() {
            self.set_toast(pick(
                self.lang,
                "插件来源不能为空",
                "plugin source cannot be empty",
            ));
            return;
        }
        self.open_confirm(
            Confirm::new(
                pick(self.lang, "安装插件", "Install plugin"),
                pick(
                    self.lang,
                    format!("确认安装插件？\n来源：{source}"),
                    format!("install this plugin?\nsource: {source}"),
                ),
            ),
            Pending::PluginInstall(source),
        );
    }

    /// 表单字段取值（缺失按空串处理）
    fn form_pair<'a>(pairs: &'a [(String, String)], key: &str) -> &'a str {
        pairs
            .iter()
            .find(|(k, _)| k == key)
            .map_or("", |(_, value)| value.as_str())
    }

    /// 表单里的备注：空白视为清除 / 不设置
    fn form_label(pairs: &[(String, String)]) -> Option<String> {
        let raw = Self::form_pair(pairs, "label").trim();
        (!raw.is_empty()).then(|| raw.to_owned())
    }

    /// 提交创建备份表单
    pub(super) fn submit_backup_create(&mut self, server: &str, pairs: &[(String, String)]) {
        let kind = match Self::form_pair(pairs, "kind") {
            "full" => mcsup::domain::backup::BackupKind::Full,
            "incremental" => mcsup::domain::backup::BackupKind::Incremental,
            other => {
                self.set_toast(pick(
                    self.lang,
                    format!("备份类型非法：{other}"),
                    format!("invalid backup kind: {other}"),
                ));
                return;
            }
        };
        let label = Self::form_label(pairs);
        self.set_toast(pick(
            self.lang,
            format!("备份 {server}…"),
            format!("backing up {server}…"),
        ));
        self.source.backup_create(server, label.as_deref(), kind);
    }

    /// 提交修改备注表单
    pub(super) fn submit_backup_label(
        &mut self,
        server: &str,
        snapshot: &str,
        pairs: &[(String, String)],
    ) {
        let label = Self::form_label(pairs);
        match self
            .source
            .backup_update_label(server, snapshot, label.as_deref())
        {
            Ok(msg) => self.set_toast(msg),
            Err(err) => self.set_toast(err),
        }
    }

    /// 提交恢复到新服务器的表单
    pub(super) fn submit_backup_restore_new(
        &mut self,
        server: &str,
        snapshot: &str,
        pairs: &[(String, String)],
    ) {
        let raw = Self::form_pair(pairs, "name").trim();
        let name = match mcsup::domain::server::meta::ServerName::parse(raw) {
            Ok(name) => name,
            Err(err) => {
                self.set_toast(pick(
                    self.lang,
                    format!("服务器名非法：{err}"),
                    format!("invalid server name: {err}"),
                ));
                return;
            }
        };
        let target_name = name.as_str().to_owned();
        self.open_confirm(
            Confirm::new(
                pick(
                    self.lang,
                    format!("恢复到新服务器 {target_name}"),
                    format!("Restore to new server {target_name}"),
                ),
                pick(
                    self.lang,
                    format!("将把快照 {snapshot} 恢复到新服务器 {target_name}，原服务器不受影响。"),
                    format!(
                        "Snapshot {snapshot} will be restored into new server {target_name}; the source server is left untouched."
                    ),
                ),
            ),
            Pending::Restore {
                server: server.to_owned(),
                snapshot: snapshot.to_owned(),
                target: mcsup::domain::backup::RestoreTarget::NewServer { name },
            },
        );
    }

    /// 提交清理策略表单：解析后先生成 dry-run 预览
    pub(super) fn submit_backup_prune(&mut self, server: &str, pairs: &[(String, String)]) {
        let keep_raw = Self::form_pair(pairs, "keep").trim();
        let keep = if keep_raw.is_empty() {
            None
        } else {
            let Ok(n) = keep_raw.parse::<usize>() else {
                self.set_toast(pick(
                    self.lang,
                    "保留数量必须是非负整数",
                    "keep count must be a non-negative integer",
                ));
                return;
            };
            Some(n)
        };
        let age_raw = Self::form_pair(pairs, "older_than").trim();
        let older_than_secs = if age_raw.is_empty() {
            None
        } else {
            match mcsup::domain::backup::parse_age(age_raw) {
                Ok(secs) => Some(secs),
                Err(err) => {
                    self.set_toast(pick(
                        self.lang,
                        format!("时长非法：{age_raw}（{err}）"),
                        format!("invalid age: {age_raw} ({err})"),
                    ));
                    return;
                }
            }
        };
        let retention = mcsup::domain::backup::RetentionInput {
            keep,
            older_than_secs,
        };
        if retention.resolve().is_err() {
            self.set_toast(pick(
                self.lang,
                "保留数量与删除时长只能二选一",
                "keep count and age threshold are mutually exclusive",
            ));
            return;
        }
        if self.source.request_backup_prune_preview(server, retention) {
            self.set_toast(pick(
                self.lang,
                "正在生成清理预览…",
                "preparing prune preview…",
            ));
            return;
        }
        match self.source.backup_prune_preview(server, retention) {
            Ok(outcome) => self.open_backup_prune_preview(server, retention, &outcome),
            Err(err) => self.set_toast(err),
        }
    }

    /// 打开创建备份表单（选择类型并可填写备注）
    pub(super) fn open_backup_create_form(&mut self, server: &str) {
        use crate::tui::form::{ChoiceOption, Field};
        use mcsup::domain::backup::BackupKind;
        let default_kind = if self.tab == Tab::Backups
            && self.backup_server.as_deref() == Some(server)
            && !self.backup_loading
            && self.backup_error.is_none()
        {
            BackupKind::default_for(
                self.backup_rows
                    .iter()
                    .any(|snapshot| snapshot.status.is_restorable()),
            )
        } else {
            self.source.backup_default_kind(server)
        };
        let fields = vec![
            Field::choice(
                "kind",
                pick(self.lang, "备份类型", "backup kind"),
                default_kind.as_str(),
                vec![
                    ChoiceOption::new(BackupKind::Full.as_str(), pick(self.lang, "全量", "full")),
                    ChoiceOption::new(
                        BackupKind::Incremental.as_str(),
                        pick(self.lang, "增量", "incremental"),
                    ),
                ],
            ),
            Field::text("label", pick(self.lang, "备注", "label"), "").optional(),
        ];
        self.modal = Some(Modal::Form {
            form: Form::new(
                pick(
                    self.lang,
                    format!("创建备份 · {server}"),
                    format!("Create backup · {server}"),
                ),
                fields,
            ),
            purpose: FormPurpose::BackupCreate {
                server: server.to_owned(),
            },
        });
    }

    /// 打开修改快照备注表单
    pub(super) fn open_backup_label_form(&mut self, server: &str, snapshot: &str, label: &str) {
        use crate::tui::form::Field;
        let fields = vec![Field::text("label", pick(self.lang, "备注", "label"), label).optional()];
        self.modal = Some(Modal::Form {
            form: Form::new(
                pick(
                    self.lang,
                    format!("修改备注 · {snapshot}"),
                    format!("Edit label · {snapshot}"),
                ),
                fields,
            ),
            purpose: FormPurpose::BackupLabel {
                server: server.to_owned(),
                snapshot: snapshot.to_owned(),
            },
        });
    }

    /// 打开恢复目标选择（原地 / 恢复到新服务器）
    pub(super) fn open_backup_restore_picker(&mut self, server: &str, snapshot: &str) {
        self.modal = Some(Modal::Picker {
            picker: Picker::new(
                pick(
                    self.lang,
                    format!("恢复快照 · {snapshot}"),
                    format!("Restore snapshot · {snapshot}"),
                ),
                vec![
                    pick(self.lang, "原地恢复", "restore in place"),
                    pick(self.lang, "恢复到新服务器", "restore to a new server"),
                ],
            ),
            purpose: PickerPurpose::BackupRestoreTarget {
                server: server.to_owned(),
                snapshot: snapshot.to_owned(),
            },
        });
    }

    /// 打开恢复为新服务器时的名字输入表单
    pub(super) fn open_backup_restore_new_form(&mut self, server: &str, snapshot: &str) {
        use crate::tui::form::Field;
        let fields = vec![Field::required(
            "name",
            pick(self.lang, "新服务器名", "new server name"),
            format!("{server}-restored"),
        )];
        self.modal = Some(Modal::Form {
            form: Form::new(
                pick(
                    self.lang,
                    format!("恢复到新服务器 · {snapshot}"),
                    format!("Restore to new server · {snapshot}"),
                ),
                fields,
            ),
            purpose: FormPurpose::BackupRestoreNew {
                server: server.to_owned(),
                snapshot: snapshot.to_owned(),
            },
        });
    }

    /// 打开清理策略表单（保留数量 / 早于时长，二选一）
    pub(super) fn open_backup_prune_form(&mut self, server: &str) {
        use crate::tui::form::Field;
        let fields = vec![
            Field::number(
                "keep",
                pick(self.lang, "保留最近 N 份", "keep latest N"),
                "",
                0,
                1_000_000,
            )
            .optional(),
            Field::text(
                "older_than",
                pick(self.lang, "删除早于时长", "older than"),
                "",
            )
            .optional(),
        ];
        self.modal = Some(Modal::Form {
            form: Form::new(
                pick(
                    self.lang,
                    format!("清理备份 · {server}"),
                    format!("Prune backups · {server}"),
                ),
                fields,
            ),
            purpose: FormPurpose::BackupPrune {
                server: server.to_owned(),
            },
        });
    }

    /// 展示 dry-run 清理预览并等待确认
    pub(super) fn open_backup_prune_preview(
        &mut self,
        server: &str,
        retention: mcsup::domain::backup::RetentionInput,
        outcome: &mcsup::service::PruneOutcome,
    ) {
        let bytes = crate::output::human_bytes(outcome.bytes_reclaimed);
        let mut body = if outcome.removed.is_empty() {
            pick(
                self.lang,
                "不会删除任何快照（可能只回收无引用对象）。".to_owned(),
                "No snapshots will be deleted (unreferenced objects may still be reclaimed)."
                    .to_owned(),
            )
        } else {
            pick(
                self.lang,
                format!(
                    "将删除 {} 个快照，回收 {} 个对象 · {bytes}：",
                    outcome.removed.len(),
                    outcome.objects_reclaimed
                ),
                format!(
                    "Will delete {} snapshot(s), reclaim {} object(s) · {bytes}:",
                    outcome.removed.len(),
                    outcome.objects_reclaimed
                ),
            )
        };
        for snap in outcome.removed.iter().take(12) {
            let label = snap
                .label
                .as_deref()
                .map_or_else(String::new, |l| format!(" · {l}"));
            let _ = write!(body, "\n  {} {}{}", snap.id, snap.files, label);
        }
        if outcome.removed.len() > 12 {
            body.push_str(&pick(
                self.lang,
                format!("\n  …另有 {} 个", outcome.removed.len() - 12),
                format!("\n  …and {} more", outcome.removed.len() - 12),
            ));
        }
        self.open_confirm(
            Confirm::new(
                pick(
                    self.lang,
                    format!("清理备份 · {server}"),
                    format!("Prune backups · {server}"),
                ),
                body,
            ),
            Pending::Prune {
                server: server.to_owned(),
                retention,
            },
        );
    }
}
