use super::*;
use crate::core::FormatGroup;
use gpui_kit::component::{
    menu::{DropdownMenu, PopupMenuItem},
    popover::Popover,
};

pub(super) struct FormatPicker {
    groups: &'static [FormatGroup],
    selected: Vec<&'static str>,
    other: Entity<InputState>,
}

fn toggle_formats(selected: &mut Vec<&'static str>, formats: &[&'static str]) {
    let complete = formats.iter().all(|ext| selected.contains(ext));
    selected.retain(|ext| !formats.contains(ext));
    if !complete {
        selected.extend_from_slice(formats);
    }
}

impl FormatPicker {
    pub(super) fn new(
        groups: &'static [FormatGroup],
        hint: &'static str,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let other = cx.new(|cx| InputState::new(win, cx).placeholder(hint));
        cx.subscribe(&other, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            groups,
            selected: Vec::new(),
            other,
        }
    }

    pub(super) fn value(&self, cx: &App) -> String {
        let custom = self.other.read(cx).value();
        self.selected
            .iter()
            .copied()
            .chain(
                custom
                    .split([',', '，'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
            )
            .collect::<Vec<_>>()
            .join(",")
    }

    fn item(
        picker: &Entity<Self>,
        label: String,
        formats: &'static [&'static str],
        checked: bool,
    ) -> PopupMenuItem {
        let view = picker.downgrade();
        PopupMenuItem::new(label)
            .checked(checked)
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |s, cx| {
                    toggle_formats(&mut s.selected, formats);
                    cx.notify()
                });
            })
    }
}

impl Render for FormatPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let other = self.other.clone();
        let custom = !other.read(cx).value().trim().is_empty();
        let mut body = row().flex_wrap().gap_2().child(
            Button::new("all-formats")
                .label("不限")
                .when(self.selected.is_empty() && !custom, |b| b.primary())
                .on_click(cx.listener(|s, _, win, cx| {
                    s.selected.clear();
                    s.other.update(cx, |v, cx| v.set_value("", win, cx));
                    cx.notify()
                })),
        );
        for &(name, formats) in self.groups {
            let count = formats
                .iter()
                .filter(|ext| self.selected.contains(ext))
                .count();
            let view = cx.weak_entity();
            let label = match count {
                0 => name.to_string(),
                n if n == formats.len() => format!("{name} · 全部"),
                n => format!("{name} · {n}"),
            };
            body = body.child(
                Button::new(name)
                    .label(label)
                    .icon(icon("chevron-down"))
                    .when(count > 0, |b| b.primary())
                    .dropdown_menu(move |mut menu, _, cx| {
                        let Some(view) = view.upgrade() else {
                            return menu;
                        };
                        let picker = view.read(cx);
                        let all = formats.iter().all(|ext| picker.selected.contains(ext));
                        let choice = if all { "取消全选" } else { "全选" };
                        menu = menu
                            .min_w(px(152.))
                            .max_h(px(340.))
                            .scrollable(true)
                            .item(Self::item(&view, format!("{choice}{name}"), formats, false))
                            .separator();
                        for ext in formats {
                            menu = menu.item(Self::item(
                                &view,
                                ext.to_ascii_uppercase(),
                                std::slice::from_ref(ext),
                                picker.selected.contains(ext),
                            ));
                        }
                        menu
                    }),
            );
        }
        body.child(
            Popover::new("other-formats")
                .trigger(
                    Button::new("other")
                        .label("其他")
                        .icon(icon("chevron-down"))
                        .when(custom, |b| b.primary()),
                )
                .content(move |_, _, _| {
                    column()
                        .w(px(256.))
                        .gap_2()
                        .child("其他扩展名")
                        .child(Input::new(&other).aria_label("其他扩展名").cleanable(true))
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::toggle_formats;

    #[test]
    fn selecting_a_partial_group_completes_it_then_clears_only_that_group() {
        let images = &["jpg", "png"];
        let mut selected = vec!["mp4", "jpg"];
        toggle_formats(&mut selected, images);
        assert_eq!(selected, ["mp4", "jpg", "png"]);
        toggle_formats(&mut selected, &["png"]);
        assert_eq!(selected, ["mp4", "jpg"]);
        toggle_formats(&mut selected, images);
        toggle_formats(&mut selected, images);
        assert_eq!(selected, ["mp4"]);
    }
}
