//! Dockable panels (#32). Each page is a [`DockArea`] of panels the Owner can
//! drag to split or stack as tabs, resize at every gap, zoom, and hide (the
//! eye button in its title bar; the top bar's Panels menu shows it again).
//! Each page's layout, hidden panels included, is saved to a JSON file in
//! the support folder and comes back on launch; View > Reset Layout puts the
//! current page back to its default.
//!
//! A panel is a thin view: it asks the [`Workspace`] for its title, its
//! title-bar extras and its body, so the render code stays where it was.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, WeakEntity,
    Window, div, px,
};
use gpui::{AnyView, Axis, Div, Pixels, Stateful};
use gpui_base::ResizeHandleContext;
use gpui_component::button::Button;
use gpui_component::dock::{
    BasePanel, BasePanelView, DockArea, DockAreaRenderer, DockAreaState, DockContext, DockEvent,
    DockLayout, DockPlacement, DockSkin, DropIndicator, NodeId, Panel, PanelControl, PanelEvent,
    PanelState, TabGroupContext, TabGroupRenderer, panel_handle, register_panel,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Placement, v_flex};

use super::{Section, Workspace};
use crate::theme::{CARD_RADIUS, GAP, Palette};

/// Bump when the panels or their defaults change: a saved layout from
/// another version is dropped for the default.
const LAYOUT_VERSION: usize = 1;

/// What a panel shows: a title, extras pinned to the title bar's end, and
/// its body.
pub struct PanelParts {
    pub title: SharedString,
    pub right: Option<AnyElement>,
    pub body: AnyElement,
}

impl PanelParts {
    pub fn new(
        title: impl Into<SharedString>,
        right: Option<AnyElement>,
        body: impl IntoElement,
    ) -> Self {
        Self {
            title: title.into(),
            right,
            body: body.into_any_element(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PanelKind {
    Queue,
    Log,
    Progress,
    Details,
    PostOptions,
    History,
    Overview,
    Published,
    LibraryUsage,
    Activity,
    Failures,
    Counts,
    General,
    Claude,
    Facebook,
    LibrarySettings,
    Tools,
}

impl PanelKind {
    const ALL: [PanelKind; 17] = [
        Self::Queue,
        Self::Log,
        Self::Progress,
        Self::Details,
        Self::PostOptions,
        Self::History,
        Self::Overview,
        Self::Published,
        Self::LibraryUsage,
        Self::Activity,
        Self::Failures,
        Self::Counts,
        Self::General,
        Self::Claude,
        Self::Facebook,
        Self::LibrarySettings,
        Self::Tools,
    ];

    /// The title it has when it has nothing better to show.
    pub fn title(self) -> &'static str {
        match self {
            Self::Queue => "Queue",
            Self::Log => "Log",
            Self::Progress => "Progress",
            Self::Details => "Details",
            Self::PostOptions => "Post options",
            Self::History => "History",
            Self::Overview => "Overview",
            Self::Published => "Published",
            Self::LibraryUsage | Self::LibrarySettings => "Library",
            Self::Activity => "Activity",
            Self::Failures => "Failures by cause",
            Self::Counts => "Counts",
            Self::General => "General",
            Self::Claude => "Claude",
            Self::Facebook => "Facebook",
            Self::Tools => "Tools",
        }
    }

    /// The name saved layouts know it by. Never change one.
    fn name(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Log => "log",
            Self::Progress => "progress",
            Self::Details => "details",
            Self::PostOptions => "post-options",
            Self::History => "history",
            Self::Overview => "stats-overview",
            Self::Published => "stats-published",
            Self::LibraryUsage => "stats-library",
            Self::Activity => "stats-activity",
            Self::Failures => "stats-failures",
            Self::Counts => "stats-counts",
            Self::General => "settings-general",
            Self::Claude => "settings-claude",
            Self::Facebook => "settings-facebook",
            Self::LibrarySettings => "settings-library",
            Self::Tools => "settings-tools",
        }
    }
}

/// One panel: asks the Workspace what to draw for its kind.
pub struct DockPanel {
    kind: PanelKind,
    workspace: WeakEntity<Workspace>,
    focus: FocusHandle,
}

impl DockPanel {
    fn parts(&self, cx: &mut App) -> Option<PanelParts> {
        let kind = self.kind;
        self.workspace
            .update(cx, |ws, cx| ws.panel_parts(kind, cx))
            .ok()
    }
}

impl EventEmitter<PanelEvent> for DockPanel {}

impl Focusable for DockPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for DockPanel {
    fn panel_name(&self) -> &'static str {
        self.kind.name()
    }

    fn closable(&self, _: &App) -> bool {
        false
    }

    fn zoomable(&self, _: &App) -> bool {
        true
    }
}

impl Panel for DockPanel {
    /// Hide and zoom are the only controls, so they're buttons, not a menu.
    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        Some(PanelControl::Toolbar)
    }

    fn toolbar_buttons(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<Vec<Button>> {
        let (kind, workspace) = (self.kind, self.workspace.clone());
        Some(vec![
            Button::new("hide-panel")
                .icon(IconName::EyeOff)
                .tooltip("Hide (show it again from Panels in the top bar)")
                .on_click(move |_, window, cx| {
                    let _ = workspace.update(cx, |ws, cx| ws.toggle_panel(kind, window, cx));
                }),
        ])
    }

    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.parts(cx).map(|p| p.title).unwrap_or_default()
    }

    fn title_suffix(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        self.parts(cx).and_then(|p| p.right)
    }
}

impl Render for DockPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self
            .parts(cx)
            .map_or_else(|| div().into_any_element(), |p| p.body);
        // Scrolls when its content doesn't fit. The wider right padding
        // leaves a gap between the content and the scrollbar at the edge.
        v_flex()
            .size_full()
            .pl_3()
            .pr_6()
            .pb_3()
            .overflow_y_scrollbar()
            .child(body)
    }
}

fn new_panel(kind: PanelKind, workspace: WeakEntity<Workspace>, cx: &mut App) -> Entity<DockPanel> {
    cx.new(|cx| DockPanel {
        kind,
        workspace,
        focus: cx.focus_handle(),
    })
}

/// One page's dock area, and its saved layout's subscription.
pub struct PageDock {
    pub area: Entity<DockArea>,
    _saved: Subscription,
}

/// Tells the dock how to rebuild each kind of panel from a saved layout.
pub fn register_panels(workspace: WeakEntity<Workspace>, cx: &mut App) {
    for kind in PanelKind::ALL {
        let workspace = workspace.clone();
        register_panel(cx, kind.name(), move |_, _, cx| {
            panel_handle(new_panel(kind, workspace.clone(), cx))
        });
    }
}

/// Builds `section`'s dock area from its saved layout, or the default.
pub fn page_dock(section: Section, window: &mut Window, cx: &mut Context<Workspace>) -> PageDock {
    let workspace = cx.weak_entity();
    let mut dock_skin = None;
    let area = cx.new(|cx| {
        let skin = DockSkin::new(cx);
        dock_skin = Some(skin.clone());
        DockArea::new(page_id(section), Some(LAYOUT_VERSION), window, cx)
            .with_renderer(Rc::new(IslandSkin(skin)))
    });
    // The gaps already separate the cards; no lines in them. Set once the
    // area exists: the setter redraws it.
    if let Some(skin) = dock_skin {
        skin.set_split_divider_line_visible(false, cx);
    }
    let saved = std::fs::read_to_string(layout_path(section))
        .ok()
        .and_then(|json| serde_json::from_str::<DockAreaState>(&json).ok())
        .filter(|state| state.version == Some(LAYOUT_VERSION));
    area.update(cx, |area, cx| {
        let loaded = saved.is_some_and(|state| area.load(state, window, cx).is_ok());
        if !loaded {
            area.set_center(default_layout(section, &workspace, cx), window, cx);
        }
    });
    let _saved = cx.subscribe(&area, move |_, area, event: &DockEvent, cx| {
        if matches!(event, DockEvent::LayoutChanged) {
            save_layout(section, &area.read(cx).dump(cx));
        }
    });
    PageDock { area, _saved }
}

/// Puts `section`'s panels back where they start.
pub fn reset_layout(
    section: Section,
    dock: &PageDock,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let workspace = cx.weak_entity();
    let layout = default_layout(section, &workspace, cx);
    dock.area
        .update(cx, |area, cx| area.set_center(layout, window, cx));
    let _ = std::fs::remove_file(layout_path(section));
}

/// The panels `section` is made of, in the order the Panels menu lists them.
pub fn page_panels(section: Section) -> &'static [PanelKind] {
    use PanelKind::*;
    match section {
        Section::Queue => &[Queue, Log, Progress, Details, PostOptions],
        Section::History => &[History],
        Section::Stats => &[
            Overview,
            Published,
            LibraryUsage,
            Activity,
            Failures,
            Counts,
        ],
        Section::Settings => &[General, LibrarySettings, Tools, Facebook, Claude],
    }
}

/// The panels the page shows; the rest of its panels are hidden.
pub fn shown_panels(dock: &PageDock, cx: &App) -> Vec<(PanelKind, Entity<DockPanel>)> {
    let area = dock.area.read(cx);
    area.layout(DockPlacement::Center)
        .into_iter()
        .flat_map(|tree| tree.panels())
        .filter_map(|id| area.panel(id)?.view().downcast::<DockPanel>().ok())
        .map(|panel| (panel.read(cx).kind, panel))
        .collect()
}

/// Hides `kind` if the page shows it, or shows it again in a card of its
/// own beside the page's first. The page's last panel stays, so the page is
/// never empty. The dock saves the change like any other layout change.
pub fn toggle_panel(
    dock: &PageDock,
    kind: PanelKind,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let shown = shown_panels(dock, cx);
    if let Some((_, panel)) = shown.iter().find(|(k, _)| *k == kind) {
        if shown.len() > 1 {
            let panel = panel.clone();
            dock.area
                .update(cx, |area, cx| area.remove_panel(panel, window, cx));
        }
        return;
    }
    let panel = panel_handle(new_panel(kind, cx.weak_entity(), cx));
    let id = panel.panel_id(cx);
    dock.area.update(cx, |area, cx| {
        area.set_zoomed_out(window, cx);
        // Added as a tab of the first card, then split out beside it.
        area.add_panel_view(panel, DockPlacement::Center, None, window, cx);
        let node = area
            .layout(DockPlacement::Center)
            .and_then(|tree| tree.find_panel_node(id));
        if let Some(node) = node {
            area.split_at(node, id, Placement::Right, window, cx);
        }
    });
}

fn page_id(section: Section) -> &'static str {
    match section {
        Section::Queue => "queue",
        Section::History => "history",
        Section::Stats => "stats",
        Section::Settings => "settings",
    }
}

/// `~/Library/Application Support/vidpipe/layouts/<page>.json`.
fn layout_path(section: Section) -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("vidpipe/layouts")
        .join(format!("{}.json", page_id(section)))
}

fn save_layout(section: Section, state: &DockAreaState) {
    let path = layout_path(section);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // A layout that can't be saved only costs the Owner their arrangement.
    if let Ok(json) = serde_json::to_string_pretty(state) {
        let _ = std::fs::write(path, json);
    }
}

fn default_layout(section: Section, workspace: &WeakEntity<Workspace>, cx: &mut App) -> DockLayout {
    let mut tab = |kind| {
        let panel = new_panel(kind, workspace.clone(), cx);
        DockLayout::tabs().panel_view(panel_handle(panel), cx)
    };
    use PanelKind::*;
    match section {
        Section::Queue => DockLayout::h_split()
            .child(
                DockLayout::v_split().child(tab(Queue), None).child(
                    DockLayout::h_split()
                        .child(tab(Log), None)
                        .child(tab(Progress), Some(px(320.))),
                    Some(px(180.)),
                ),
                None,
            )
            .child(
                DockLayout::v_split()
                    .child(tab(Details), None)
                    .child(tab(PostOptions), Some(px(280.))),
                Some(px(380.)),
            ),
        Section::History => DockLayout::h_split().child(tab(History), None),
        Section::Stats => DockLayout::v_split()
            .child(tab(Overview), Some(px(150.)))
            .child(
                DockLayout::h_split()
                    .child(tab(Published), None)
                    .child(tab(LibraryUsage), Some(px(380.))),
                Some(px(260.)),
            )
            .child(
                DockLayout::h_split()
                    .child(tab(Activity), None)
                    .child(tab(Failures), Some(px(380.))),
                Some(px(240.)),
            )
            .child(tab(Counts), None),
        Section::Settings => DockLayout::h_split()
            .child(
                DockLayout::v_split()
                    .child(tab(General), None)
                    .child(tab(LibrarySettings), None)
                    .child(tab(Tools), None),
                None,
            )
            .child(
                DockLayout::v_split()
                    .child(tab(Facebook), None)
                    .child(tab(Claude), None),
                None,
            ),
    }
}

/// GPUI Kit's dock look, but each tab group is a card with canvas gaps
/// between them, like the cards before the panels were dockable.
struct IslandSkin(Rc<DockSkin>);

/// Half the gap around each card, so two cards are a gap apart.
fn half_gap() -> Pixels {
    GAP / 2.
}

impl DockAreaRenderer for IslandSkin {
    fn frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.0.frame(window, cx)
    }

    fn split_frame(
        &self,
        node: NodeId,
        axis: Axis,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        self.0
            .split_frame(node, axis, window, cx)
            .bg(Palette::canvas())
    }

    fn center_frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.0.center_frame(window, cx).bg(Palette::canvas())
    }

    fn render_split_handle(
        &self,
        handle: &ResizeHandleContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.0.render_split_handle(handle, window, cx)
    }

    fn closed_dock_extent(&self, placement: DockPlacement) -> Pixels {
        self.0.closed_dock_extent(placement)
    }

    fn render_dock(
        &self,
        dock: &DockContext,
        content: AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.0.render_dock(dock, content, window, cx)
    }

    fn build_placeholder(
        &self,
        state: &PanelState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<dyn BasePanelView>> {
        self.0.build_placeholder(state, window, cx)
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(IslandGroup(self.0.tab_group_renderer()))
    }
}

/// A tab group drawn as a card: its tab bar is the card's top, its content
/// the rest, inset half a gap from its slot.
struct IslandGroup(Rc<dyn TabGroupRenderer>);

impl TabGroupRenderer for IslandGroup {
    fn frame(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.0
            .frame(group, window, cx)
            .bg(Palette::canvas())
            .p(half_gap())
    }

    fn content_frame(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        self.0
            .content_frame(group, window, cx)
            .bg(Palette::card())
            .border_1()
            .border_t_0()
            .border_color(Palette::border())
            .rounded_b(CARD_RADIUS)
            .overflow_hidden()
    }

    fn render_tab_bar(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        div()
            .flex_none()
            .bg(Palette::card())
            .border_1()
            .border_b_0()
            .border_color(Palette::border())
            .rounded_t(CARD_RADIUS)
            .overflow_hidden()
            .child(self.0.render_tab_bar(group, window, cx))
            .into_any_element()
    }

    fn render_active_panel(
        &self,
        panel: AnyView,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.0.render_active_panel(panel, group, window, cx)
    }

    fn render_drop_indicator(
        &self,
        indicator: DropIndicator,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.0.render_drop_indicator(indicator, window, cx)
    }

    fn render_empty(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.0.render_empty(group, window, cx)
    }
}
