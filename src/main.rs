#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod database;

use std::{path::PathBuf, time::Duration};

use anyhow::Result;
use database::{Database, Note, NoteSummary};
use gpui::{
    App, Application, Bounds, ClipboardItem, Context, Entity, InteractiveElement, IntoElement,
    KeyBinding, ParentElement, PromptButton, PromptLevel, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, WindowBounds, WindowOptions, actions,
    div, point, prelude::*, px, rgb, size,
};
use gpui_component::{
    Disableable as _, Root, Sizable as _, Theme, ThemeMode,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};

const APP_CONTEXT: &str = "79Note";
const SIDEBAR_WIDTH: f32 = 300.0;

actions!(
    note_app,
    [NewNote, SaveNote, RefreshNotes, DeleteNote, CopyNote]
);

struct NoteApp {
    db: Option<Database>,
    notes: Vec<NoteSummary>,
    selected_id: Option<i32>,
    editing: bool,
    loading: bool,
    close_prompt_open: bool,
    search_generation: u64,
    request_generation: u64,
    detail_generation: u64,
    status_after_load: Option<String>,
    status: SharedString,
    status_is_error: bool,
    search_input: Entity<InputState>,
    title_input: Entity<InputState>,
    content_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl NoteApp {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        database: std::result::Result<Database, String>,
    ) -> Self {
        window.set_window_title("79 Note");

        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Tìm kiếm...")
                .clean_on_escape()
        });
        let title_input = cx.new(|cx| InputState::new(window, cx).placeholder("Nhập tiêu đề..."));
        let content_input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .placeholder("Nhập nội dung ghi chú...")
        });

        let search_subscription = cx.subscribe_in(
            &search_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.schedule_search(window, cx);
                }
            },
        );

        let (db, status, status_is_error) = match database {
            Ok(db) => (Some(db), "Đang kết nối Railway...".into(), false),
            Err(error) => (None, error.into(), true),
        };

        let mut app = Self {
            db,
            notes: Vec::new(),
            selected_id: None,
            editing: false,
            loading: false,
            close_prompt_open: false,
            search_generation: 0,
            request_generation: 0,
            detail_generation: 0,
            status_after_load: None,
            status,
            status_is_error,
            search_input,
            title_input,
            content_input,
            _subscriptions: vec![search_subscription],
        };
        if app.db.is_some() {
            app.initialize(window, cx);
        }
        app
    }

    fn initialize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(db) = self.db.clone() else {
            return;
        };
        self.loading = true;
        self.status = "Đang chuẩn bị cơ sở dữ liệu...".into();
        self.status_is_error = false;
        let query = self.search_input.read(cx).value().to_string();
        self.request_generation += 1;
        let generation = self.request_generation;
        let task = cx.background_executor().spawn(async move {
            db.ensure_schema()?;
            db.list_notes(&query)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_list_request(generation, result, window, cx)
            });
        })
        .detach();
    }

    fn schedule_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_generation += 1;
        let generation = self.search_generation;
        cx.spawn_in(window, async move |this, cx| {
            smol::Timer::after(Duration::from_millis(250)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.search_generation == generation {
                    this.load_notes(None, window, cx);
                }
            });
        })
        .detach();
    }

    fn load_notes(
        &mut self,
        status_after: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.db.clone() else {
            return;
        };
        self.request_generation += 1;
        let generation = self.request_generation;
        let query = self.search_input.read(cx).value().to_string();
        self.loading = true;
        self.status_after_load = status_after;
        if self.status_after_load.is_none() {
            self.status = "Đang tải danh sách...".into();
        }
        self.status_is_error = false;
        cx.notify();

        let task = cx
            .background_executor()
            .spawn(async move { db.list_notes(&query) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_list_request(generation, result, window, cx)
            });
        })
        .detach();
    }

    fn finish_list_request(
        &mut self,
        generation: u64,
        result: Result<Vec<NoteSummary>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if generation != self.request_generation {
            return;
        }
        self.loading = false;
        match result {
            Ok(notes) => {
                let selected_is_visible = self
                    .selected_id
                    .is_some_and(|id| notes.iter().any(|note| note.id == id));
                self.notes = notes;
                if self.selected_id.is_some() && !selected_is_visible && !self.editing {
                    self.set_idle(window, cx);
                }
                self.status = self
                    .status_after_load
                    .take()
                    .unwrap_or_else(|| {
                        if self.notes.is_empty() {
                            "Không có ghi chú".to_string()
                        } else {
                            format!("{} ghi chú", self.notes.len())
                        }
                    })
                    .into();
                self.status_is_error = false;
            }
            Err(error) => self.set_error(format!("Lỗi tải dữ liệu: {error}")),
        }
        cx.notify();
    }

    fn request_select(&mut self, id: i32, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.selected_id == Some(id) {
            return;
        }
        if self.editing {
            let answer = window.prompt(
                PromptLevel::Warning,
                "Hủy thay đổi?",
                Some("Bạn đang soạn ghi chú. Hủy thay đổi và mở ghi chú khác?"),
                &[
                    PromptButton::ok("Hủy thay đổi"),
                    PromptButton::cancel("Tiếp tục sửa"),
                ],
                cx,
            );
            cx.spawn_in(window, async move |this, cx| {
                if matches!(answer.await, Ok(0)) {
                    let _ = this.update_in(cx, |this, window, cx| this.load_note(id, window, cx));
                }
            })
            .detach();
        } else {
            self.load_note(id, window, cx);
        }
    }

    fn load_note(&mut self, id: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(db) = self.db.clone() else {
            return;
        };
        self.detail_generation += 1;
        let generation = self.detail_generation;
        self.loading = true;
        self.status = "Đang tải ghi chú...".into();
        self.status_is_error = false;
        cx.notify();

        let task = cx
            .background_executor()
            .spawn(async move { db.get_note(id) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if generation != this.detail_generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(Some(note)) => this.show_note(note, window, cx),
                    Ok(None) => {
                        this.set_error("Ghi chú không còn tồn tại".to_string());
                        this.set_idle(window, cx);
                        this.load_notes(None, window, cx);
                    }
                    Err(error) => this.set_error(format!("Lỗi tải ghi chú: {error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_note(&mut self, note: Note, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_id = Some(note.id);
        self.editing = false;
        self.title_input
            .update(cx, |state, cx| state.set_value(note.title, window, cx));
        self.content_input
            .update(cx, |state, cx| state.set_value(note.content, window, cx));
        self.status = "Đang xem ghi chú".into();
        self.status_is_error = false;
    }

    fn request_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        if self.editing {
            let answer = window.prompt(
                PromptLevel::Warning,
                "Hủy thay đổi?",
                Some("Hủy ghi chú đang soạn và tạo ghi chú mới?"),
                &[
                    PromptButton::ok("Tạo mới"),
                    PromptButton::cancel("Tiếp tục sửa"),
                ],
                cx,
            );
            cx.spawn_in(window, async move |this, cx| {
                if matches!(answer.await, Ok(0)) {
                    let _ = this.update_in(cx, |this, window, cx| this.start_new(window, cx));
                }
            })
            .detach();
        } else {
            self.start_new(window, cx);
        }
    }

    fn start_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_id = None;
        self.editing = true;
        self.title_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.content_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.title_input
            .update(cx, |state, cx| state.focus(window, cx));
        self.status = "Ghi chú mới".into();
        self.status_is_error = false;
        cx.notify();
    }

    fn start_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_id.is_none() || self.loading || self.editing {
            return;
        }
        self.editing = true;
        self.content_input
            .update(cx, |state, cx| state.focus(window, cx));
        self.status = "Đang chỉnh sửa".into();
        self.status_is_error = false;
        cx.notify();
    }

    fn request_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing || self.loading {
            return;
        }
        let title = self.title_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            let _ = window.prompt(
                PromptLevel::Warning,
                "Thiếu tiêu đề",
                Some("Vui lòng nhập tiêu đề trước khi lưu."),
                &[PromptButton::ok("Đã hiểu")],
                cx,
            );
            self.title_input
                .update(cx, |state, cx| state.focus(window, cx));
            return;
        }
        let content = self.content_input.read(cx).value().to_string();
        let current_id = self.selected_id;
        let Some(db) = self.db.clone() else {
            return;
        };
        self.loading = true;
        self.status = "Đang lưu...".into();
        self.status_is_error = false;
        cx.notify();

        let saved_title = title.clone();
        let task = cx
            .background_executor()
            .spawn(async move { db.save_note(current_id, &title, &content) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                match result {
                    Ok(id) => {
                        this.selected_id = Some(id);
                        this.editing = false;
                        let message = if current_id.is_some() {
                            format!("Đã cập nhật '{saved_title}'")
                        } else {
                            format!("Đã tạo '{saved_title}'")
                        };
                        this.load_notes(Some(message), window, cx);
                    }
                    Err(error) => this.set_error(format!("Lỗi lưu ghi chú: {error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn request_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected_id else {
            return;
        };
        if self.loading {
            return;
        }
        let title = self.title_input.read(cx).value().to_string();
        let detail = format!("Xóa vĩnh viễn ghi chú '{title}'?");
        let answer = window.prompt(
            PromptLevel::Warning,
            "Xác nhận xóa",
            Some(&detail),
            &[PromptButton::ok("Xóa"), PromptButton::cancel("Không xóa")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.delete_note(id, title, window, cx)
                });
            }
        })
        .detach();
    }

    fn delete_note(&mut self, id: i32, title: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(db) = self.db.clone() else {
            return;
        };
        self.loading = true;
        self.status = "Đang xóa...".into();
        self.status_is_error = false;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { db.delete_note(id) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                match result {
                    Ok(()) => {
                        this.set_idle(window, cx);
                        this.load_notes(Some(format!("Đã xóa '{title}'")), window, cx);
                    }
                    Err(error) => this.set_error(format!("Lỗi xóa ghi chú: {error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.set_idle(window, cx);
        self.load_notes(Some("Danh sách đã được làm mới".to_string()), window, cx);
    }

    fn copy_content(&mut self, cx: &mut Context<Self>) {
        let content = self.content_input.read(cx).value().to_string();
        if content.is_empty() {
            self.status = "Không có nội dung để sao chép".into();
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(content));
            self.status = "Đã sao chép nội dung".into();
        }
        self.status_is_error = false;
        cx.notify();
    }

    fn set_idle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_id = None;
        self.editing = false;
        self.title_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.content_input
            .update(cx, |state, cx| state.set_value("", window, cx));
    }

    fn set_error(&mut self, message: String) {
        self.loading = false;
        self.status = message.into();
        self.status_is_error = true;
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let can_edit = self.selected_id.is_some() && !self.editing && !self.loading;
        let can_save = self.editing && !self.loading;
        let can_delete = self.selected_id.is_some() && !self.loading;
        h_flex()
            .h(px(46.))
            .px_3()
            .gap_1()
            .items_center()
            .bg(rgb(0xf8f9fa))
            .border_b_1()
            .border_color(rgb(0xdde1e7))
            .child(
                Button::new("toolbar-new")
                    .label("+ Mới")
                    .small()
                    .tooltip("Tạo ghi chú mới (Ctrl+N)")
                    .on_click(cx.listener(|this, _, window, cx| this.request_new(window, cx))),
            )
            .child(
                Button::new("toolbar-edit")
                    .label("Sửa")
                    .small()
                    .disabled(!can_edit)
                    .on_click(cx.listener(|this, _, window, cx| this.start_editing(window, cx))),
            )
            .child(
                Button::new("toolbar-save")
                    .label("Lưu")
                    .small()
                    .primary()
                    .disabled(!can_save)
                    .loading(self.loading && self.editing)
                    .tooltip("Lưu ghi chú (Ctrl+S)")
                    .on_click(cx.listener(|this, _, window, cx| this.request_save(window, cx))),
            )
            .child(
                Button::new("toolbar-refresh")
                    .label("Làm mới")
                    .small()
                    .disabled(self.loading)
                    .tooltip("Tải lại danh sách (F5)")
                    .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
            )
            .child(
                Button::new("toolbar-delete")
                    .label("Xóa")
                    .small()
                    .danger()
                    .disabled(!can_delete)
                    .on_click(cx.listener(|this, _, window, cx| this.request_delete(window, cx))),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_id = self.selected_id;
        let rows = self
            .notes
            .iter()
            .cloned()
            .map(|note| {
                let id = note.id;
                let selected = selected_id == Some(id);
                div()
                    .id(SharedString::from(format!("note-{id}")))
                    .min_h(px(56.))
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(0xf0f2f5))
                    .cursor_pointer()
                    .when(selected, |row| {
                        row.bg(rgb(0xcfe2ff))
                            .border_l_2()
                            .border_color(rgb(0x6ea8fe))
                    })
                    .when(!selected, |row| row.hover(|row| row.bg(rgb(0xf8f9fa))))
                    .child(
                        v_flex()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(0x212529))
                                    .truncate()
                                    .child(note.title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0x6c757d))
                                    .child(note.updated_label),
                            ),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.request_select(id, window, cx)),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        v_flex()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(0xffffff))
            .border_r_1()
            .border_color(rgb(0xdde1e7))
            .child(
                h_flex()
                    .h(px(44.))
                    .px_3()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_sm()
                            .text_color(rgb(0x333333))
                            .child("Ghi chú"),
                    )
                    .child(Input::new(&self.search_input).small().flex_1()),
            )
            .child(
                v_flex()
                    .id("notes-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(rows.is_empty(), |list| {
                        list.child(
                            div()
                                .p_4()
                                .text_sm()
                                .text_center()
                                .text_color(rgb(0x8a929a))
                                .child(if self.loading {
                                    "Đang tải..."
                                } else {
                                    "Không có ghi chú"
                                }),
                        )
                    })
                    .children(rows),
            )
    }

    fn render_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.selected_id.is_none() && !self.editing {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(0xadb5bd))
                .text_lg()
                .child("Chọn ghi chú hoặc tạo mới")
                .into_any_element();
        }

        let title = self.title_input.read(cx).value();
        let content = self.content_input.read(cx).value();
        let editing = self.editing;
        v_flex()
            .size_full()
            .p_3()
            .gap_0()
            .child(
                v_flex()
                    .bg(rgb(0xffffff))
                    .border_1()
                    .border_color(rgb(0xdde1e7))
                    .rounded_t_md()
                    .px_3()
                    .pt_2()
                    .pb_3()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(0x6c757d)).child("Tiêu đề"))
                    .when(editing, |panel| {
                        panel.child(Input::new(&self.title_input).h(px(36.)))
                    })
                    .when(!editing, |panel| {
                        panel.child(
                            div()
                                .text_xl()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(rgb(0x343a40))
                                .child(title),
                        )
                    }),
            )
            .child(
                h_flex()
                    .h(px(40.))
                    .px_3()
                    .gap_2()
                    .justify_end()
                    .items_center()
                    .bg(rgb(0xf8f9fa))
                    .border_x_1()
                    .border_color(rgb(0xdde1e7))
                    .when(editing, |bar| {
                        bar.child(
                            Button::new("content-save")
                                .label("Lưu")
                                .small()
                                .primary()
                                .disabled(self.loading)
                                .on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.request_save(window, cx)
                                    }),
                                ),
                        )
                    })
                    .when(self.selected_id.is_some(), |bar| {
                        bar.child(
                            Button::new("content-copy")
                                .label("Copy")
                                .small()
                                .disabled(self.loading)
                                .on_click(cx.listener(|this, _, _, cx| this.copy_content(cx))),
                        )
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .bg(rgb(0xffffff))
                    .border_1()
                    .border_color(rgb(0xdde1e7))
                    .rounded_b_md()
                    .px_3()
                    .pt_2()
                    .pb_3()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(0x6c757d)).child("Nội dung"))
                    .when(editing, |panel| {
                        panel.child(Input::new(&self.content_input).h_full())
                    })
                    .when(!editing, |panel| {
                        panel.child(
                            div()
                                .id("note-content")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .text_sm()
                                .line_height(gpui::relative(1.5))
                                .text_color(rgb(0x343a40))
                                .child(content),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_status(&self) -> impl IntoElement {
        h_flex()
            .h(px(28.))
            .flex_shrink_0()
            .px_3()
            .items_center()
            .bg(rgb(0xf8f9fa))
            .border_t_1()
            .border_color(rgb(0xdde1e7))
            .text_xs()
            .text_color(if self.status_is_error {
                rgb(0xb42318)
            } else {
                rgb(0x495057)
            })
            .child(self.status.clone())
    }

    fn on_new_action(&mut self, _: &NewNote, window: &mut Window, cx: &mut Context<Self>) {
        self.request_new(window, cx);
    }

    fn on_save_action(&mut self, _: &SaveNote, window: &mut Window, cx: &mut Context<Self>) {
        self.request_save(window, cx);
    }

    fn on_refresh_action(&mut self, _: &RefreshNotes, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh(window, cx);
    }

    fn on_delete_action(&mut self, _: &DeleteNote, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing {
            self.request_delete(window, cx);
        }
    }

    fn on_copy_action(&mut self, _: &CopyNote, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_id.is_some() && !self.editing {
            self.copy_content(cx);
        }
    }
}

impl Render for NoteApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("79-note-app")
            .key_context(APP_CONTEXT)
            .on_action(cx.listener(Self::on_new_action))
            .on_action(cx.listener(Self::on_save_action))
            .on_action(cx.listener(Self::on_refresh_action))
            .on_action(cx.listener(Self::on_delete_action))
            .on_action(cx.listener(Self::on_copy_action))
            .size_full()
            .bg(rgb(0xf0f2f5))
            .text_color(rgb(0x212529))
            .child(self.render_toolbar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_sidebar(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.render_editor(cx)),
                    ),
            )
            .child(self.render_status())
    }
}

fn settings_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .map(|path| path.join("79-note").join("window.conf"))
}

fn load_window_bounds() -> Option<WindowBounds> {
    let value = std::fs::read_to_string(settings_path()?).ok()?;
    let mut fields = value.trim().split(',');
    let state = fields.next()?.parse::<u8>().ok()?;
    let x = fields.next()?.parse::<f32>().ok()?;
    let y = fields.next()?.parse::<f32>().ok()?;
    let width = fields.next()?.parse::<f32>().ok()?;
    let height = fields.next()?.parse::<f32>().ok()?;
    if fields.next().is_some()
        || ![x, y, width, height].into_iter().all(f32::is_finite)
        || width < 760.0
        || height < 520.0
    {
        return None;
    }
    let bounds = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
    match state {
        0 => Some(WindowBounds::Windowed(bounds)),
        1 => Some(WindowBounds::Maximized(bounds)),
        _ => None,
    }
}

fn save_window_bounds(window_bounds: WindowBounds) {
    let Some(path) = settings_path() else {
        return;
    };
    let state = match window_bounds {
        WindowBounds::Windowed(_) => 0,
        WindowBounds::Maximized(_) => 1,
        WindowBounds::Fullscreen(_) => return,
    };
    let bounds = window_bounds.get_bounds();
    let value = format!(
        "{state},{},{},{},{}",
        f32::from(bounds.origin.x),
        f32::from(bounds.origin.y),
        f32::from(bounds.size.width),
        f32::from(bounds.size.height)
    );
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let _ = std::fs::write(path, value);
}

fn run_cli_check(smoke: bool) -> Result<()> {
    let db = Database::from_env()?;
    db.ensure_schema()?;
    let count = db.note_count()?;
    if smoke {
        db.smoke_crud()?;
        println!("CRUD smoke thành công; dữ liệu đã rollback; {count} ghi chú hiện có.");
    } else {
        println!("Kết nối thành công; {count} ghi chú hiện có.");
    }
    Ok(())
}

fn main() -> Result<()> {
    let args = std::env::args().collect::<Vec<_>>();
    if args.iter().any(|arg| arg == "--check-db") {
        return run_cli_check(false);
    }
    if args.iter().any(|arg| arg == "--smoke-db") {
        return run_cli_check(true);
    }

    dotenvy::dotenv().ok();
    let database = Database::from_env().map_err(|error| error.to_string());

    Application::new().run(move |cx: &mut App| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Light, None, cx);
        let theme = Theme::global_mut(cx);
        theme.font_family = "Segoe UI".into();
        theme.font_size = px(14.);
        theme.radius = px(4.);
        theme.radius_lg = px(6.);
        theme.shadow = false;

        cx.bind_keys([
            KeyBinding::new("ctrl-n", NewNote, Some(APP_CONTEXT)),
            KeyBinding::new("ctrl-s", SaveNote, Some(APP_CONTEXT)),
            KeyBinding::new("f5", RefreshNotes, Some(APP_CONTEXT)),
            KeyBinding::new("delete", DeleteNote, Some(APP_CONTEXT)),
            KeyBinding::new("ctrl-c", CopyNote, Some(APP_CONTEXT)),
        ]);

        let window_options = WindowOptions {
            window_bounds: Some(
                load_window_bounds()
                    .unwrap_or_else(|| WindowBounds::centered(size(px(1024.), px(700.)), cx)),
            ),
            window_min_size: Some(size(px(760.), px(520.))),
            ..Default::default()
        };
        let database = database.clone();
        cx.open_window(window_options, move |window, cx| {
            let view = cx.new(|cx| NoteApp::new(window, cx, database));
            let close_view = view.clone();
            window.on_window_should_close(cx, move |window, cx| {
                let editing = close_view.read(cx).editing;
                let prompt_open = close_view.read(cx).close_prompt_open;
                if !editing {
                    save_window_bounds(window.window_bounds());
                    return true;
                }
                if prompt_open {
                    return false;
                }
                close_view.update(cx, |this, _| this.close_prompt_open = true);
                let answer = window.prompt(
                    PromptLevel::Warning,
                    "Xác nhận thoát",
                    Some("Bạn đang soạn ghi chú. Thoát và hủy thay đổi?"),
                    &[PromptButton::ok("Thoát"), PromptButton::cancel("Ở lại")],
                    cx,
                );
                let view = close_view.clone();
                window
                    .spawn(cx, async move |cx| {
                        let close = matches!(answer.await, Ok(0));
                        let _ = cx.update(|window, cx| {
                            if close {
                                save_window_bounds(window.window_bounds());
                                window.remove_window();
                            } else {
                                view.update(cx, |this, cx| {
                                    this.close_prompt_open = false;
                                    cx.notify();
                                });
                            }
                        });
                    })
                    .detach();
                false
            });
            cx.new(|cx| Root::new(view, window, cx))
        })
        .expect("Không thể mở cửa sổ 79 Note");
        cx.activate(true);
    });

    Ok(())
}
