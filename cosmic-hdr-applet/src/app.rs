// SPDX-License-Identifier: GPL-3.0-only

use crate::hdr::{self, HdrOutputs, HdrState};
use crate::model::{self, Change, Screen};
use crate::strings;
use cosmic::app::{Core, Task};
use cosmic::iced::core::window;
use cosmic::iced::window::Id;
use cosmic::iced::{Length, Rectangle, Subscription};
use cosmic::surface::action::{app_popup, destroy_popup};
use cosmic::widget::{self, slider, toggler};
use cosmic::{Application, Element, theme};
use std::collections::HashMap;
use std::process::Command;
use std::time::Duration;

const ON_ICON: &[u8] = include_bytes!("../data/icons/cosmic-hdr-on-symbolic.svg");
const OFF_ICON: &[u8] = include_bytes!("../data/icons/cosmic-hdr-off-symbolic.svg");

/// Poll interval while the popup is closed (keeps the panel icon right).
const IDLE_POLL: Duration = Duration::from_secs(5);
/// Poll interval while the popup is open.
const OPEN_POLL: Duration = Duration::from_secs(1);
/// Delay before re-reading the state after a save, so the compositor has applied it.
const AFTER_SAVE: Duration = Duration::from_millis(300);

const SETTINGS_COMMAND: &str = "cosmic-settings";
const SETTINGS_ARG: &str = "displays";

pub struct App {
    core: Core,
    popup: Option<Id>,
    /// The compositor's live HDR state, None without an HDR session.
    state: Option<HdrState>,
    /// The stored settings, or the error text of reading them.
    outputs: Result<HdrOutputs, String>,
    /// The SDR brightness being dragged, per connector; saved on release.
    dragging: HashMap<String, u32>,
}

#[derive(Clone, Debug)]
pub enum Message {
    /// Re-read the compositor state and the stored settings.
    Tick,
    Toggle(String, bool),
    SdrChanged(String, u32),
    SdrReleased(String),
    OpenSettings,
    PopupClosed(Id),
    Surface(cosmic::surface::Action<Message>),
}

impl App {
    /// Reads the compositor state and the stored settings.
    fn read(&mut self) {
        self.state = hdr::load_state();
        match hdr::load() {
            Ok(outputs) => self.outputs = Ok(outputs),
            Err(why) => {
                if self.outputs.is_ok() {
                    tracing::warn!(%why, "the stored HDR settings cannot be read");
                }
                self.outputs = Err(why.to_string());
            }
        }
    }

    fn any_active(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|state| state.outputs.values().any(|output| output.active))
    }

    fn icon(&self) -> widget::icon::Handle {
        let mut handle =
            widget::icon::from_svg_bytes(if self.any_active() { ON_ICON } else { OFF_ICON });
        handle.symbolic = true;
        handle
    }

    /// Saves one change, the way the Displays page saves its HDR settings.
    fn save(&mut self, connector: &str, change: Change) -> Task<Message> {
        match hdr::load() {
            Ok(stored) => {
                let new = model::with_change(&stored, self.state.as_ref(), connector, change);
                match hdr::save(&new) {
                    Ok(()) => self.outputs = Ok(new),
                    Err(why) => {
                        tracing::error!(why = why.to_string(), "failed to save HDR settings");
                        self.read();
                    }
                }
            }
            Err(why) => self.outputs = Err(why.to_string()),
        }

        cosmic::task::future(async {
            tokio::time::sleep(AFTER_SAVE).await;
            Message::Tick
        })
    }

    fn open_settings(&mut self) -> Task<Message> {
        match Command::new(SETTINGS_COMMAND).arg(SETTINGS_ARG).spawn() {
            // waited for, or it stays a zombie for as long as the applet runs
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(why) => tracing::warn!(%why, "could not start {SETTINGS_COMMAND}"),
        }
        match self.popup.take() {
            Some(id) => self.update(Message::Surface(destroy_popup(id))),
            None => Task::none(),
        }
    }

    fn popup_content(&self) -> Element<'_, Message> {
        let space = theme::spacing();
        let editable = self.outputs.is_ok();
        let empty = HdrOutputs::new();
        let stored = self.outputs.as_ref().unwrap_or(&empty);

        let mut list = widget::Column::new().spacing(space.space_m);
        if !editable {
            list = list.push(widget::text::body(strings::UNREADABLE));
        }
        list = match model::screen(self.state.as_ref(), stored) {
            Screen::NoHdrSession => list.push(widget::text::body(strings::NO_HDR_SESSION)),
            Screen::NoDisplay => list.push(widget::text::body(strings::NO_DISPLAY)),
            Screen::Displays(rows) => rows.into_iter().fold(list, |list, display| {
                list.push(self.display_block(display, editable))
            }),
        };

        let content = list
            .push(widget::divider::horizontal::default())
            .push(widget::button::text(strings::DISPLAY_SETTINGS).on_press(Message::OpenSettings));

        Element::from(self.core.applet.popup_container(content))
    }

    fn display_block(&self, row: model::Row, editable: bool) -> Element<'_, Message> {
        let space = theme::spacing();
        let connector = row.connector;

        // Without readable settings there is no stored switch to show: what
        // the display is doing stands in for it.
        let on = if editable { row.enabled } else { row.active };
        let mut switch = toggler(on);
        if editable {
            let name = connector.clone();
            switch = switch.on_toggle(move |on| Message::Toggle(name.clone(), on));
        }
        let head = widget::Row::new()
            .align_y(cosmic::iced::Alignment::Center)
            .push(widget::text::heading(connector.clone()).width(Length::Fill))
            .push(switch);
        let mut block = widget::Column::new().spacing(space.space_xs).push(head);

        if on {
            let min = *hdr::SDR_BRIGHTNESS_RANGE.start();
            let shown = self
                .dragging
                .get(&connector)
                .copied()
                .unwrap_or(row.sdr_brightness_nits)
                .clamp(min, row.sdr_brightness_max);
            let readout = widget::Row::new()
                .align_y(cosmic::iced::Alignment::Center)
                .push(widget::text::body(strings::SDR_BRIGHTNESS).width(Length::Fill))
                .push(widget::text::body(strings::nits(shown)));
            block = block.push(readout);
            if editable {
                let name = connector.clone();
                let release = connector.clone();
                block = block.push(
                    slider(min..=row.sdr_brightness_max, shown, move |nits| {
                        Message::SdrChanged(name.clone(), nits)
                    })
                    .on_release(Message::SdrReleased(release)),
                );
            }
        }

        if row.refused {
            block = block.push(widget::text::caption(strings::REFUSED));
        }

        block.into()
    }
}

impl cosmic::Application for App {
    type Executor = cosmic::SingleThreadExecutor;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = strings::APP_ID;

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, _flags: Self::Flags) -> (Self, Task<Message>) {
        let mut app = App {
            core,
            popup: None,
            state: None,
            outputs: Ok(HdrOutputs::new()),
            dragging: HashMap::new(),
        };
        app.read();
        (app, Task::none())
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        Some(Message::PopupClosed(id))
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => self.read(),
            Message::Toggle(connector, on) => return self.save(&connector, Change::Enabled(on)),
            Message::SdrChanged(connector, nits) => {
                self.dragging.insert(connector, nits);
            }
            Message::SdrReleased(connector) => {
                if let Some(nits) = self.dragging.remove(&connector) {
                    return self.save(&connector, Change::SdrBrightness(nits));
                }
            }
            Message::OpenSettings => return self.open_settings(),
            Message::PopupClosed(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                    self.dragging.clear();
                }
            }
            Message::Surface(action) => {
                return cosmic::task::message(cosmic::Action::Surface(action));
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let have_popup = self.popup;
        let btn = self
            .core
            .applet
            .icon_button_from_handle(self.icon())
            .on_press_with_rectangle(move |offset, bounds| {
                if let Some(id) = have_popup {
                    Message::Surface(destroy_popup(id))
                } else {
                    Message::Surface(app_popup::<App>(
                        |_| Default::default(),
                        move |state: &mut App| {
                            let new_id = Id::unique();
                            state.popup = Some(new_id);
                            state.read();
                            let mut popup_settings = state.core.applet.get_popup_settings(
                                state.core.main_window_id().unwrap(),
                                new_id,
                                None,
                                None,
                                None,
                            );
                            popup_settings.positioner.anchor_rect = Rectangle {
                                x: (bounds.x - offset.x) as i32,
                                y: (bounds.y - offset.y) as i32,
                                width: bounds.width as i32,
                                height: bounds.height as i32,
                            };
                            popup_settings
                        },
                        Some(Box::new(move |state: &App| {
                            state.popup_content().map(cosmic::Action::App)
                        })),
                    ))
                }
            });

        Element::from(self.core.applet.applet_tooltip::<Message>(
            btn,
            strings::TOOLTIP,
            self.popup.is_some(),
            Message::Surface,
            None,
        ))
    }

    fn subscription(&self) -> Subscription<Message> {
        let interval = if self.popup.is_some() {
            OPEN_POLL
        } else {
            IDLE_POLL
        };
        cosmic::iced::time::every(interval).map(|_| Message::Tick)
    }

    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        Some(cosmic::applet::style())
    }
}
