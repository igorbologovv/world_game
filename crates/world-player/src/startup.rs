//! Main menu and new-game location selection, independent of the economy.
use bevy::{
    math::DVec3,
    picking::hover::Hovered,
    prelude::*,
    ui::FocusPolicy,
    ui_widgets::{Activate, Button},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    MainMenu,
    LocationSelection,
    Playing,
}

#[derive(Resource)]
/// Startup state used internally by the player plugin.
#[doc(hidden)]
pub struct StartupFlow {
    pub(super) phase: Phase,
    pub(super) center: Option<DVec3>,
    pub(super) selected: Option<(DVec3, f64)>,
    pub(super) status: String,
    pub(super) confirm: bool,
    pub(super) map_ready: bool,
}

impl StartupFlow {
    pub fn new(enabled: bool) -> Self {
        Self {
            phase: if enabled { Phase::MainMenu } else { Phase::Playing },
            center: None,
            selected: None,
            status: "Click dry land to select a starting location.".into(),
            confirm: false,
            map_ready: false,
        }
    }

    pub fn back(&mut self) {
        *self = Self::new(true);
    }

    fn start(&mut self) {
        self.back();
        self.phase = Phase::LocationSelection;
    }
}

/// Run condition for client systems that must not handle input before gameplay.
pub fn gameplay_active(flow: Option<Res<StartupFlow>>) -> bool {
    flow.is_none_or(|flow| flow.phase == Phase::Playing)
}

#[derive(Component)]
pub(super) struct StartupPanel;
#[derive(Component)]
pub(super) struct MainMenu;
#[derive(Component)]
pub(super) struct SelectionMenu;
#[derive(Component)]
pub(super) struct SelectionStatus;
#[derive(Component)]
pub(super) struct ConfirmButton;

fn label(value: &str, size: f32) -> impl Bundle {
    (
        Text::new(value),
        TextFont { font_size: FontSize::Px(size), ..default() },
        TextColor(Color::WHITE),
    )
}

fn button() -> impl Bundle {
    (
        Button,
        Hovered::default(),
        Node {
            min_width: Val::Px(160.0),
            padding: UiRect::all(Val::Px(12.0)),
            justify_content: JustifyContent::Center,
            ..default()
        },
        BackgroundColor(Color::srgb(0.12, 0.25, 0.30)),
    )
}

pub(super) fn spawn(mut commands: Commands) {
    commands.spawn((
        MainMenu,
        StartupPanel,
        Hovered::default(),
        FocusPolicy::Block,
        GlobalZIndex(100),
        Node {
            position_type: PositionType::Absolute,
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            flex_direction: FlexDirection::Column,
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            row_gap: Val::Px(20.0),
            ..default()
        },
        BackgroundColor(Color::srgb(0.035, 0.065, 0.085)),
    )).with_children(|menu| {
        menu.spawn(label("Planetary World", 48.0));
        menu.spawn(button()).with_children(|button| { button.spawn(label("New Game", 20.0)); }).observe(
            |_: On<Activate>, mut flow: ResMut<StartupFlow>| {
                if flow.phase == Phase::MainMenu { flow.start(); }
            },
        );
        menu.spawn(button()).with_children(|button| { button.spawn(label("Exit", 20.0)); }).observe(
            |_: On<Activate>, mut exit: MessageWriter<AppExit>| {
                exit.write(AppExit::Success);
            },
        );
    });

    commands.spawn((
        SelectionMenu,
        StartupPanel,
        Hovered::default(),
        FocusPolicy::Block,
        GlobalZIndex(100),
        Visibility::Hidden,
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(16.0),
            top: Val::Px(16.0),
            width: Val::Px(340.0),
            padding: UiRect::all(Val::Px(16.0)),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(12.0),
            ..default()
        },
        BackgroundColor(Color::srgba(0.035, 0.065, 0.085, 0.94)),
    )).with_children(|menu| {
        menu.spawn(label("Choose starting location", 24.0));
        menu.spawn(label("Right-drag: rotate   Scroll: zoom", 16.0));
        menu.spawn((SelectionStatus, label("", 16.0)));
        menu.spawn((ConfirmButton, button())).with_children(|button| { button.spawn(label("Confirm", 20.0)); }).observe(
            |_: On<Activate>, mut flow: ResMut<StartupFlow>| {
                if flow.phase == Phase::LocationSelection && flow.selected.is_some() {
                    flow.confirm = true;
                }
            },
        );
        menu.spawn(button()).with_children(|button| { button.spawn(label("Back", 20.0)); }).observe(
            |_: On<Activate>, mut flow: ResMut<StartupFlow>| { flow.back(); },
        );
    });
}

pub(super) fn update_ui(
    flow: Res<StartupFlow>,
    mut main: Query<&mut Visibility, (With<MainMenu>, Without<SelectionMenu>)>,
    mut selection: Query<&mut Visibility, (With<SelectionMenu>, Without<MainMenu>)>,
    mut hud: Query<&mut Visibility, (
        Or<(With<crate::player::Controls>, With<crate::trip::TripPanelInput>)>,
        Without<MainMenu>, Without<SelectionMenu>,
    )>,
    mut status: Query<&mut Text, With<SelectionStatus>>,
    mut confirm: Query<&mut BackgroundColor, With<ConfirmButton>>,
) {
    let visible = |show| if show { Visibility::Inherited } else { Visibility::Hidden };
    for mut node in &mut main { node.set_if_neq(visible(flow.phase == Phase::MainMenu)); }
    for mut node in &mut selection { node.set_if_neq(visible(flow.phase == Phase::LocationSelection)); }
    for mut node in &mut hud { node.set_if_neq(visible(flow.phase == Phase::Playing)); }
    for mut text in &mut status {
        if text.0 != flow.status { text.0.clone_from(&flow.status); }
    }
    for mut color in &mut confirm {
        color.set_if_neq(BackgroundColor(if flow.selected.is_some() {
            Color::srgb(0.12, 0.42, 0.32)
        } else { Color::srgb(0.18, 0.20, 0.21) }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_can_start_and_cancel_location_selection() {
        let mut flow = StartupFlow::new(true);
        assert_eq!(flow.phase, Phase::MainMenu);
        flow.start();
        assert_eq!(flow.phase, Phase::LocationSelection);
        flow.selected = Some((DVec3::X, 100.0));
        flow.confirm = true;
        flow.back();
        assert_eq!(flow.phase, Phase::MainMenu);
        assert!(flow.selected.is_none());
        assert!(!flow.confirm);
        assert_eq!(StartupFlow::new(false).phase, Phase::Playing);
    }
}
