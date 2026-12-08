use crate::i18n::tr;
use eframe::egui::{
    self, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2,
};
use rshell_core::config::{
    DockEdgeSide, DockNodeConfig, DockSlotKind, DockSplitAxis, WorkspaceLayoutConfig,
};
use uuid::Uuid;

pub const DOCK_GAP: f32 = 6.0;
pub const ROOT_EDGE_MARGIN: f32 = 16.0;
pub const LEAF_EDGE_FRACTION: f32 = 0.28;
pub const COLLAPSE_THRESHOLD_PX: f32 = 68.0;
pub const EDGE_STRIP_WIDTH: f32 = 28.0;
pub const MIN_SPLIT_RATIO: f32 = 0.14;
pub const MAX_SPLIT_RATIO: f32 = 0.86;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DockItem {
    Sessions,
    Sftp,
    AiChat,
    CommandHistory,
    Terminal(Uuid),
    EmptyTerminal,
}

impl DockItem {
    pub fn is_tool(self) -> bool {
        matches!(
            self,
            Self::Sessions | Self::Sftp | Self::AiChat | Self::CommandHistory
        )
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Terminal(_) | Self::EmptyTerminal)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Sessions => tr("会话管理器"),
            Self::Sftp => tr("SFTP 文件"),
            Self::AiChat => tr("AI 对话"),
            Self::CommandHistory => tr("本地命令历史"),
            Self::Terminal(_) => tr("终端"),
            Self::EmptyTerminal => tr("终端"),
        }
    }

    pub fn short_title(self) -> &'static str {
        match self {
            Self::Sessions => tr("会话"),
            Self::Sftp => "SFTP",
            Self::AiChat => "AI",
            Self::CommandHistory => tr("历史"),
            Self::Terminal(_) | Self::EmptyTerminal => tr("终端"),
        }
    }

    pub fn to_slot_kind(self) -> DockSlotKind {
        match self {
            Self::Sessions => DockSlotKind::Sessions,
            Self::Sftp => DockSlotKind::Sftp,
            Self::AiChat => DockSlotKind::AiChat,
            Self::CommandHistory => DockSlotKind::CommandHistory,
            Self::Terminal(_) | Self::EmptyTerminal => DockSlotKind::TerminalSlot,
        }
    }

    pub fn from_slot_kind(slot: DockSlotKind) -> Self {
        match slot {
            DockSlotKind::Sessions => Self::Sessions,
            DockSlotKind::Sftp => Self::Sftp,
            DockSlotKind::AiChat => Self::AiChat,
            DockSlotKind::CommandHistory => Self::CommandHistory,
            DockSlotKind::TerminalSlot => Self::EmptyTerminal,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitAxis {
    Horizontal,
    Vertical,
}

impl From<SplitAxis> for DockSplitAxis {
    fn from(value: SplitAxis) -> Self {
        match value {
            SplitAxis::Horizontal => Self::Horizontal,
            SplitAxis::Vertical => Self::Vertical,
        }
    }
}

impl From<DockSplitAxis> for SplitAxis {
    fn from(value: DockSplitAxis) -> Self {
        match value {
            DockSplitAxis::Horizontal => Self::Horizontal,
            DockSplitAxis::Vertical => Self::Vertical,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeSide {
    Left,
    Right,
}

impl From<EdgeSide> for DockEdgeSide {
    fn from(value: EdgeSide) -> Self {
        match value {
            EdgeSide::Left => Self::Left,
            EdgeSide::Right => Self::Right,
        }
    }
}

impl From<DockEdgeSide> for EdgeSide {
    fn from(value: DockEdgeSide) -> Self {
        match value {
            DockEdgeSide::Left => Self::Left,
            DockEdgeSide::Right => Self::Right,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropSide {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropTarget {
    RootEdge(DropSide),
    LeafEdge { leaf_id: Uuid, side: DropSide },
    LeafCenter { leaf_id: Uuid },
}

impl DropTarget {
    pub fn label(self) -> &'static str {
        match self {
            Self::RootEdge(DropSide::Left) => tr("停靠到最左侧"),
            Self::RootEdge(DropSide::Right) => tr("停靠到最右侧"),
            Self::RootEdge(DropSide::Top) => tr("停靠到顶部"),
            Self::RootEdge(DropSide::Bottom) => tr("停靠到底部"),
            Self::LeafEdge {
                side: DropSide::Left,
                ..
            } => tr("左侧分屏"),
            Self::LeafEdge {
                side: DropSide::Right,
                ..
            } => tr("右侧分屏"),
            Self::LeafEdge {
                side: DropSide::Top,
                ..
            } => tr("上方堆叠"),
            Self::LeafEdge {
                side: DropSide::Bottom,
                ..
            } => tr("下方堆叠"),
            Self::LeafCenter { .. } => tr("合并为标签页"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutPreset {
    ThreePanels,
    Classic,
    RightSide,
    Focus,
}

impl LayoutPreset {
    pub const ALL: [Self; 4] = [
        Self::ThreePanels,
        Self::Classic,
        Self::RightSide,
        Self::Focus,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ThreePanels => tr("三组件"),
            Self::Classic => tr("左右"),
            Self::RightSide => tr("靠右"),
            Self::Focus => tr("专注"),
        }
    }
}

#[derive(Clone, Debug)]
pub enum DockNode {
    Split {
        id: Uuid,
        axis: SplitAxis,
        ratio: f32,
        first: Box<DockNode>,
        second: Box<DockNode>,
    },
    Leaf {
        id: Uuid,
        items: Vec<DockItem>,
        active: DockItem,
    },
}

impl DockNode {
    pub fn leaf(items: Vec<DockItem>, active: DockItem) -> Self {
        let active = if items.contains(&active) {
            active
        } else {
            items[0]
        };
        Self::Leaf {
            id: Uuid::new_v4(),
            items,
            active,
        }
    }

    pub fn split(axis: SplitAxis, ratio: f32, first: DockNode, second: DockNode) -> Self {
        Self::Split {
            id: Uuid::new_v4(),
            axis,
            ratio: ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO),
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    pub fn single_tool(&self) -> Option<DockItem> {
        match self {
            Self::Leaf { items, .. } if items.len() == 1 && items[0].is_tool() => Some(items[0]),
            _ => None,
        }
    }

    fn contains(&self, target: DockItem) -> bool {
        match self {
            Self::Leaf { items, .. } => items.contains(&target),
            Self::Split { first, second, .. } => first.contains(target) || second.contains(target),
        }
    }

    fn find_leaf_containing(&self, target: DockItem) -> Option<Uuid> {
        match self {
            Self::Leaf { id, items, .. } if items.contains(&target) => Some(*id),
            Self::Leaf { .. } => None,
            Self::Split { first, second, .. } => first
                .find_leaf_containing(target)
                .or_else(|| second.find_leaf_containing(target)),
        }
    }

    fn find_leaf_mut(&mut self, leaf_id: Uuid) -> Option<(&mut Vec<DockItem>, &mut DockItem)> {
        match self {
            Self::Leaf { id, items, active } if *id == leaf_id => Some((items, active)),
            Self::Leaf { .. } => None,
            Self::Split { first, second, .. } => first
                .find_leaf_mut(leaf_id)
                .or_else(|| second.find_leaf_mut(leaf_id)),
        }
    }

    fn collect_terminal_leaf_ids(&self, out: &mut Vec<Uuid>) {
        match self {
            Self::Leaf { id, items, .. } => {
                if items.iter().any(|item| item.is_terminal()) {
                    out.push(*id);
                }
            }
            Self::Split { first, second, .. } => {
                first.collect_terminal_leaf_ids(out);
                second.collect_terminal_leaf_ids(out);
            }
        }
    }

    fn collect_leaf_ids(&self, out: &mut Vec<Uuid>) {
        match self {
            Self::Leaf { id, .. } => out.push(*id),
            Self::Split { first, second, .. } => {
                first.collect_leaf_ids(out);
                second.collect_leaf_ids(out);
            }
        }
    }

    fn set_split_ratio(&mut self, split_id: Uuid, new_ratio: f32) -> bool {
        match self {
            Self::Split {
                id,
                ratio,
                first,
                second,
                ..
            } => {
                if *id == split_id {
                    *ratio = new_ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
                    return true;
                }
                first.set_split_ratio(split_id, new_ratio)
                    || second.set_split_ratio(split_id, new_ratio)
            }
            Self::Leaf { .. } => false,
        }
    }

    fn remove_item(self, target: DockItem) -> (Option<Self>, bool) {
        match self {
            Self::Leaf {
                id,
                mut items,
                mut active,
            } => {
                let Some(pos) = items.iter().position(|item| *item == target) else {
                    return (Some(Self::Leaf { id, items, active }), false);
                };
                items.remove(pos);
                if items.is_empty() {
                    return (None, true);
                }
                if active == target {
                    active = items[pos.min(items.len() - 1)];
                }
                (Some(Self::Leaf { id, items, active }), true)
            }
            Self::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => {
                let (first_next, removed_first) = first.remove_item(target);
                let (second_next, removed_second) = second.remove_item(target);
                let removed = removed_first || removed_second;
                match (first_next, second_next) {
                    (Some(a), Some(b)) => (
                        Some(Self::Split {
                            id,
                            axis,
                            ratio,
                            first: Box::new(a),
                            second: Box::new(b),
                        }),
                        removed,
                    ),
                    (Some(only), None) | (None, Some(only)) => (Some(only), removed),
                    (None, None) => (None, removed),
                }
            }
        }
    }

    fn remove_item_in_leaf(self, leaf_id: Uuid, target: DockItem) -> (Option<Self>, bool) {
        match self {
            Self::Leaf {
                id,
                mut items,
                mut active,
            } if id == leaf_id => {
                let Some(pos) = items.iter().position(|item| *item == target) else {
                    return (Some(Self::Leaf { id, items, active }), false);
                };
                items.remove(pos);
                if items.is_empty() {
                    return (None, true);
                }
                if active == target {
                    active = items[pos.min(items.len() - 1)];
                }
                (Some(Self::Leaf { id, items, active }), true)
            }
            Self::Leaf { .. } => (Some(self), false),
            Self::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => {
                let (first_next, removed_first) = first.remove_item_in_leaf(leaf_id, target);
                let (second_next, removed_second) = if removed_first {
                    (Some(*second), false)
                } else {
                    second.remove_item_in_leaf(leaf_id, target)
                };
                let removed = removed_first || removed_second;
                match (first_next, second_next) {
                    (Some(a), Some(b)) => (
                        Some(Self::Split {
                            id,
                            axis,
                            ratio,
                            first: Box::new(a),
                            second: Box::new(b),
                        }),
                        removed,
                    ),
                    (Some(only), None) | (None, Some(only)) => (Some(only), removed),
                    (None, None) => (None, removed),
                }
            }
        }
    }

    fn insert_at_leaf(
        self,
        leaf_id: Uuid,
        item: DockItem,
        side: Option<DropSide>,
    ) -> (Self, Option<Uuid>) {
        match self {
            Self::Leaf {
                id,
                mut items,
                active,
            } if id == leaf_id => match side {
                None => {
                    if matches!(item, DockItem::Terminal(_)) {
                        items.retain(|i| *i != DockItem::EmptyTerminal);
                    }
                    if item == DockItem::EmptyTerminal
                        && items.iter().any(|i| matches!(i, DockItem::Terminal(_)))
                    {
                        return (Self::Leaf { id, items, active }, Some(id));
                    }
                    if !items.contains(&item) {
                        items.push(item);
                    }
                    (
                        Self::Leaf {
                            id,
                            items,
                            active: item,
                        },
                        Some(id),
                    )
                }
                Some(drop_side) => {
                    let existing = Self::Leaf { id, items, active };
                    let incoming = Self::leaf(vec![item], item);
                    let incoming_id = match &incoming {
                        Self::Leaf { id, .. } => *id,
                        _ => unreachable!(),
                    };
                    let (axis, first, second) = match drop_side {
                        DropSide::Left => (SplitAxis::Horizontal, incoming, existing),
                        DropSide::Right => (SplitAxis::Horizontal, existing, incoming),
                        DropSide::Top => (SplitAxis::Vertical, incoming, existing),
                        DropSide::Bottom => (SplitAxis::Vertical, existing, incoming),
                    };
                    (Self::split(axis, 0.5, first, second), Some(incoming_id))
                }
            },
            Self::Leaf { .. } => (self, None),
            Self::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => {
                let (first_next, inserted) = first.insert_at_leaf(leaf_id, item, side);
                if inserted.is_some() {
                    return (
                        Self::Split {
                            id,
                            axis,
                            ratio,
                            first: Box::new(first_next),
                            second,
                        },
                        inserted,
                    );
                }
                let (second_next, inserted) = second.insert_at_leaf(leaf_id, item, side);
                (
                    Self::Split {
                        id,
                        axis,
                        ratio,
                        first: Box::new(first_next),
                        second: Box::new(second_next),
                    },
                    inserted,
                )
            }
        }
    }

    fn to_config(&self) -> DockNodeConfig {
        match self {
            Self::Split {
                axis,
                ratio,
                first,
                second,
                ..
            } => DockNodeConfig::Split {
                axis: (*axis).into(),
                ratio: *ratio,
                first: Box::new(first.to_config()),
                second: Box::new(second.to_config()),
            },
            Self::Leaf { items, active, .. } => {
                let mut slots = Vec::new();
                for item in items {
                    let slot = item.to_slot_kind();
                    if !slots.contains(&slot) {
                        slots.push(slot);
                    }
                }
                let active_slot = active.to_slot_kind();
                DockNodeConfig::Leaf {
                    items: slots,
                    active: active_slot,
                }
            }
        }
    }

    fn from_config(cfg: &DockNodeConfig) -> Self {
        match cfg {
            DockNodeConfig::Split {
                axis,
                ratio,
                first,
                second,
            } => Self::split(
                (*axis).into(),
                *ratio,
                Self::from_config(first),
                Self::from_config(second),
            ),
            DockNodeConfig::Leaf { items, active } => {
                let mapped: Vec<DockItem> = items
                    .iter()
                    .copied()
                    .map(DockItem::from_slot_kind)
                    .collect();
                let active_item = DockItem::from_slot_kind(*active);
                Self::leaf(mapped, active_item)
            }
        }
    }

    fn compute_layout(
        &self,
        rect: Rect,
        gap: f32,
        leaves: &mut Vec<(Uuid, Rect)>,
        handles: &mut Vec<SplitHandle>,
    ) {
        match self {
            Self::Leaf { id, .. } => {
                leaves.push((*id, rect));
            }
            Self::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => {
                let ratio = ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
                let (first_rect, handle_rect, second_rect) = match axis {
                    SplitAxis::Horizontal => {
                        let usable = (rect.width() - gap).max(1.0);
                        let first_w = usable * ratio;
                        let split_x = rect.left() + first_w;
                        (
                            Rect::from_min_max(rect.min, Pos2::new(split_x, rect.bottom())),
                            Rect::from_min_max(
                                Pos2::new(split_x, rect.top()),
                                Pos2::new(split_x + gap, rect.bottom()),
                            ),
                            Rect::from_min_max(Pos2::new(split_x + gap, rect.top()), rect.max),
                        )
                    }
                    SplitAxis::Vertical => {
                        let usable = (rect.height() - gap).max(1.0);
                        let first_h = usable * ratio;
                        let split_y = rect.top() + first_h;
                        (
                            Rect::from_min_max(rect.min, Pos2::new(rect.right(), split_y)),
                            Rect::from_min_max(
                                Pos2::new(rect.left(), split_y),
                                Pos2::new(rect.right(), split_y + gap),
                            ),
                            Rect::from_min_max(Pos2::new(rect.left(), split_y + gap), rect.max),
                        )
                    }
                };
                handles.push(SplitHandle {
                    split_id: *id,
                    axis: *axis,
                    rect: handle_rect,
                    parent_rect: rect,
                    first_is_single_tool: first.single_tool(),
                    second_is_single_tool: second.single_tool(),
                });
                first.compute_layout(first_rect, gap, leaves, handles);
                second.compute_layout(second_rect, gap, leaves, handles);
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct SplitHandle {
    pub split_id: Uuid,
    pub axis: SplitAxis,
    pub rect: Rect,
    pub parent_rect: Rect,
    pub first_is_single_tool: Option<DockItem>,
    pub second_is_single_tool: Option<DockItem>,
}

#[derive(Clone, Debug)]
pub struct FloatingPanel {
    pub item: DockItem,
    pub rect: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DockDragPayload {
    pub item: DockItem,
    pub source_leaf: Option<Uuid>,
}

#[derive(Clone, Debug)]
pub struct DockWorkspace {
    pub root: Option<DockNode>,
    pub focused_leaf: Option<Uuid>,
    pub collapsed: Vec<(DockItem, EdgeSide)>,
    pub floating: Vec<FloatingPanel>,
    pub dirty: bool,
}

impl Default for DockWorkspace {
    fn default() -> Self {
        Self::preset(LayoutPreset::Classic, &[], None)
    }
}

impl DockWorkspace {
    pub fn preset(preset: LayoutPreset, tab_ids: &[Uuid], active_tab: Option<Uuid>) -> Self {
        let term_leaf = Self::make_terminal_leaf(tab_ids, active_tab);
        let term_id = match &term_leaf {
            DockNode::Leaf { id, .. } => *id,
            _ => unreachable!(),
        };
        let root = match preset {
            LayoutPreset::Classic => DockNode::split(
                SplitAxis::Horizontal,
                0.24,
                DockNode::leaf(vec![DockItem::Sessions], DockItem::Sessions),
                term_leaf,
            ),
            LayoutPreset::ThreePanels => {
                let left_lower = DockNode::split(
                    SplitAxis::Vertical,
                    0.50,
                    DockNode::leaf(vec![DockItem::Sftp], DockItem::Sftp),
                    DockNode::leaf(vec![DockItem::AiChat], DockItem::AiChat),
                );
                let left_col = DockNode::split(
                    SplitAxis::Vertical,
                    0.37,
                    DockNode::leaf(vec![DockItem::Sessions], DockItem::Sessions),
                    left_lower,
                );
                DockNode::split(SplitAxis::Horizontal, 0.28, left_col, term_leaf)
            }
            LayoutPreset::RightSide => {
                let right_col = DockNode::split(
                    SplitAxis::Vertical,
                    0.50,
                    DockNode::leaf(vec![DockItem::Sessions], DockItem::Sessions),
                    DockNode::leaf(vec![DockItem::AiChat], DockItem::AiChat),
                );
                DockNode::split(SplitAxis::Horizontal, 0.72, term_leaf, right_col)
            }
            LayoutPreset::Focus => term_leaf,
        };
        Self {
            root: Some(root),
            focused_leaf: Some(term_id),
            collapsed: Vec::new(),
            floating: Vec::new(),
            dirty: false,
        }
    }

    fn make_terminal_leaf(tab_ids: &[Uuid], active_tab: Option<Uuid>) -> DockNode {
        if tab_ids.is_empty() {
            DockNode::leaf(vec![DockItem::EmptyTerminal], DockItem::EmptyTerminal)
        } else {
            let items: Vec<DockItem> = tab_ids.iter().copied().map(DockItem::Terminal).collect();
            let active = active_tab
                .filter(|id| tab_ids.contains(id))
                .map(DockItem::Terminal)
                .unwrap_or(items[0]);
            DockNode::leaf(items, active)
        }
    }

    pub fn from_config(
        cfg: &WorkspaceLayoutConfig,
        tab_ids: &[Uuid],
        active_tab: Option<Uuid>,
    ) -> Self {
        let clean = cfg.sanitized();
        let Some(root_cfg) = clean.root.as_ref() else {
            return Self::preset(LayoutPreset::Classic, tab_ids, active_tab);
        };
        let root = DockNode::from_config(root_cfg);
        let collapsed = clean
            .collapsed
            .into_iter()
            .filter_map(|(slot, side)| {
                let item = DockItem::from_slot_kind(slot);
                item.is_tool().then_some((item, side.into()))
            })
            .collect();
        let mut ws = Self {
            root: Some(root),
            focused_leaf: None,
            collapsed,
            floating: Vec::new(),
            dirty: false,
        };
        ws.sync_terminals(tab_ids, active_tab);
        ws.dirty = false;
        ws
    }

    pub fn to_config(&self) -> WorkspaceLayoutConfig {
        WorkspaceLayoutConfig {
            root: self.root.as_ref().map(DockNode::to_config),
            collapsed: self
                .collapsed
                .iter()
                .filter(|(item, _)| item.is_tool())
                .map(|(item, side)| (item.to_slot_kind(), (*side).into()))
                .collect(),
        }
        .sanitized()
    }

    pub fn is_docked(&self, item: DockItem) -> bool {
        self.root.as_ref().is_some_and(|node| node.contains(item))
    }

    pub fn is_collapsed(&self, item: DockItem) -> bool {
        self.collapsed.iter().any(|(i, _)| *i == item)
    }

    pub fn is_floating(&self, item: DockItem) -> bool {
        self.floating.iter().any(|p| p.item == item)
    }

    pub fn is_visible(&self, item: DockItem) -> bool {
        self.is_docked(item) || self.is_floating(item)
    }

    pub fn active_preset(&self) -> Option<LayoutPreset> {
        let has_sessions = self.is_visible(DockItem::Sessions);
        let has_sftp = self.is_visible(DockItem::Sftp);
        let has_ai = self.is_visible(DockItem::AiChat);
        if !has_sessions && !has_sftp && !has_ai {
            return Some(LayoutPreset::Focus);
        }
        if has_sessions && has_sftp && has_ai {
            return Some(LayoutPreset::ThreePanels);
        }
        if has_sessions
            && !has_sftp
            && !has_ai
            && let Some(DockNode::Split {
                axis: SplitAxis::Horizontal,
                first,
                ..
            }) = self.root.as_ref()
            && first.contains(DockItem::Sessions)
        {
            return Some(LayoutPreset::Classic);
        }
        if has_sessions
            && !has_sftp
            && has_ai
            && let Some(DockNode::Split {
                axis: SplitAxis::Horizontal,
                second,
                ..
            }) = self.root.as_ref()
            && second.contains(DockItem::Sessions)
            && second.contains(DockItem::AiChat)
        {
            return Some(LayoutPreset::RightSide);
        }
        None
    }

    pub fn apply_preset(
        &mut self,
        preset: LayoutPreset,
        tab_ids: &[Uuid],
        active_tab: Option<Uuid>,
    ) {
        *self = Self::preset(preset, tab_ids, active_tab);
        self.dirty = true;
    }

    pub fn reset_default(&mut self, tab_ids: &[Uuid], active_tab: Option<Uuid>) {
        *self = Self::preset(LayoutPreset::Classic, tab_ids, active_tab);
        self.dirty = false;
    }

    pub fn toggle_tool(&mut self, item: DockItem) {
        debug_assert!(item.is_tool());
        if self.is_docked(item) || self.is_floating(item) {
            self.remove_item(item);
        } else if self.is_collapsed(item) {
            self.restore_from_edge(item);
        } else {
            self.ensure_tool_visible(item);
        }
    }

    pub fn ensure_tool_visible(&mut self, item: DockItem) {
        debug_assert!(item.is_tool());
        if let Some(leaf_id) = self
            .root
            .as_ref()
            .and_then(|r| r.find_leaf_containing(item))
        {
            if let Some(root) = self.root.as_mut()
                && let Some((_, active)) = root.find_leaf_mut(leaf_id)
            {
                *active = item;
            }
            self.focused_leaf = Some(leaf_id);
            return;
        }
        if self.is_collapsed(item) {
            self.restore_from_edge(item);
            return;
        }
        if self.is_floating(item) {
            return;
        }
        let side = match item {
            DockItem::Sessions => DropSide::Left,
            DockItem::Sftp => DropSide::Bottom,
            DockItem::AiChat => DropSide::Right,
            DockItem::CommandHistory => DropSide::Bottom,
            DockItem::Terminal(_) | DockItem::EmptyTerminal => DropSide::Right,
        };
        self.dock_item(item, DropTarget::RootEdge(side));
    }

    pub fn remove_item(&mut self, item: DockItem) -> bool {
        let mut changed = false;
        let prev_collapsed = self.collapsed.len();
        self.collapsed.retain(|(i, _)| *i != item);
        changed |= self.collapsed.len() != prev_collapsed;

        let prev_floating = self.floating.len();
        self.floating.retain(|p| p.item != item);
        changed |= self.floating.len() != prev_floating;

        if let Some(root) = self.root.take() {
            let (next_root, removed) = root.remove_item(item);
            self.root = next_root;
            changed |= removed;
        }
        if changed {
            self.dirty = true;
        }
        changed
    }

    pub fn remove_item_in_leaf(&mut self, leaf_id: Uuid, item: DockItem) -> bool {
        let Some(root) = self.root.take() else {
            return false;
        };
        let (next_root, removed) = root.remove_item_in_leaf(leaf_id, item);
        self.root = next_root;
        if removed {
            let mut all_leaves = Vec::new();
            let mut term_leaves = Vec::new();
            if let Some(root) = self.root.as_ref() {
                root.collect_leaf_ids(&mut all_leaves);
                root.collect_terminal_leaf_ids(&mut term_leaves);
            }
            if self.focused_leaf.is_none_or(|id| !all_leaves.contains(&id)) {
                self.focused_leaf = term_leaves
                    .first()
                    .copied()
                    .or_else(|| all_leaves.first().copied());
            }
            self.dirty = true;
        }
        removed
    }

    pub fn can_close_empty_terminal(&self, leaf_id: Uuid) -> bool {
        let Some(DockNode::Leaf { items, .. }) = self.find_node(leaf_id) else {
            return false;
        };
        if !items.contains(&DockItem::EmptyTerminal) {
            return false;
        }
        let has_other_terminal = items.iter().any(|i| matches!(i, DockItem::Terminal(_)));
        has_other_terminal || self.terminal_leaf_count() > 1
    }

    pub fn close_empty_terminal(&mut self, leaf_id: Uuid) -> bool {
        if !self.can_close_empty_terminal(leaf_id) {
            return false;
        }
        self.remove_item_in_leaf(leaf_id, DockItem::EmptyTerminal)
    }

    pub fn split_leaf_with_empty_terminal(&mut self, leaf_id: Uuid, side: DropSide) -> bool {
        let Some(root) = self.root.take() else {
            let leaf = DockNode::leaf(vec![DockItem::EmptyTerminal], DockItem::EmptyTerminal);
            let id = match &leaf {
                DockNode::Leaf { id, .. } => *id,
                _ => unreachable!(),
            };
            self.root = Some(leaf);
            self.focused_leaf = Some(id);
            self.dirty = true;
            return true;
        };
        let (next, inserted) = root.insert_at_leaf(leaf_id, DockItem::EmptyTerminal, Some(side));
        self.root = Some(next);
        if let Some(new_id) = inserted {
            self.focused_leaf = Some(new_id);
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn dock_item(&mut self, item: DockItem, target: DropTarget) {
        self.dock_item_from(item, None, target);
    }

    pub fn dock_item_from(
        &mut self,
        item: DockItem,
        source_leaf: Option<Uuid>,
        target: DropTarget,
    ) {
        // Avoid no-op drop onto self single-item leaf
        if let DropTarget::LeafCenter { leaf_id } | DropTarget::LeafEdge { leaf_id, .. } = target
            && let Some(src_leaf) = source_leaf.or_else(|| {
                self.root
                    .as_ref()
                    .and_then(|root| root.find_leaf_containing(item))
            })
            && src_leaf == leaf_id
        {
            if let Some(DockNode::Leaf { items, .. }) = self.find_node(leaf_id)
                && items.len() == 1
            {
                return;
            }
            if matches!(target, DropTarget::LeafCenter { .. }) {
                return;
            }
        }

        // Remove from previous location first
        self.collapsed.retain(|(i, _)| *i != item);
        self.floating.retain(|p| p.item != item);
        if let Some(root) = self.root.take() {
            let (next_root, _) = if let Some(src_leaf) = source_leaf {
                root.remove_item_in_leaf(src_leaf, item)
            } else {
                root.remove_item(item)
            };
            self.root = next_root;
        }

        match target {
            DropTarget::RootEdge(side) => {
                let incoming = DockNode::leaf(vec![item], item);
                let incoming_id = match &incoming {
                    DockNode::Leaf { id, .. } => *id,
                    _ => unreachable!(),
                };
                self.root = match self.root.take() {
                    None => Some(incoming),
                    Some(existing) => {
                        let (axis, ratio, first, second) = match side {
                            DropSide::Left => (SplitAxis::Horizontal, 0.25, incoming, existing),
                            DropSide::Right => (SplitAxis::Horizontal, 0.72, existing, incoming),
                            DropSide::Top => (SplitAxis::Vertical, 0.28, incoming, existing),
                            DropSide::Bottom => (SplitAxis::Vertical, 0.68, existing, incoming),
                        };
                        Some(DockNode::split(axis, ratio, first, second))
                    }
                };
                self.focused_leaf = Some(incoming_id);
            }
            DropTarget::LeafEdge { leaf_id, side } => {
                if let Some(root) = self.root.take() {
                    let (next, inserted) = root.insert_at_leaf(leaf_id, item, Some(side));
                    self.root = Some(next);
                    if let Some(id) = inserted {
                        self.focused_leaf = Some(id);
                    } else {
                        self.dock_item(item, DropTarget::RootEdge(side));
                        return;
                    }
                } else {
                    let leaf = DockNode::leaf(vec![item], item);
                    let id = match &leaf {
                        DockNode::Leaf { id, .. } => *id,
                        _ => unreachable!(),
                    };
                    self.root = Some(leaf);
                    self.focused_leaf = Some(id);
                }
            }
            DropTarget::LeafCenter { leaf_id } => {
                if let Some(root) = self.root.take() {
                    let (next, inserted) = root.insert_at_leaf(leaf_id, item, None);
                    self.root = Some(next);
                    if let Some(id) = inserted {
                        self.focused_leaf = Some(id);
                    } else {
                        self.dock_item(item, DropTarget::RootEdge(DropSide::Right));
                        return;
                    }
                } else {
                    let leaf = DockNode::leaf(vec![item], item);
                    let id = match &leaf {
                        DockNode::Leaf { id, .. } => *id,
                        _ => unreachable!(),
                    };
                    self.root = Some(leaf);
                    self.focused_leaf = Some(id);
                }
            }
        }
        self.dirty = true;
    }

    pub fn collapse_to_edge(&mut self, item: DockItem, side: EdgeSide) {
        if !item.is_tool() {
            return;
        }
        self.remove_item(item);
        if !self.collapsed.iter().any(|(i, _)| *i == item) {
            self.collapsed.push((item, side));
        }
        self.dirty = true;
    }

    pub fn restore_from_edge(&mut self, item: DockItem) {
        let side = self
            .collapsed
            .iter()
            .find(|(i, _)| *i == item)
            .map(|(_, side)| *side)
            .unwrap_or(EdgeSide::Left);
        self.collapsed.retain(|(i, _)| *i != item);
        let drop_side = match side {
            EdgeSide::Left => DropSide::Left,
            EdgeSide::Right => DropSide::Right,
        };
        self.dock_item(item, DropTarget::RootEdge(drop_side));
    }

    pub fn float_item(&mut self, item: DockItem, default_rect: Rect) {
        if !item.is_tool() {
            return;
        }
        self.remove_item(item);
        self.floating.push(FloatingPanel {
            item,
            rect: default_rect,
        });
        self.dirty = true;
    }

    pub fn set_split_ratio(&mut self, split_id: Uuid, ratio: f32) {
        if let Some(root) = self.root.as_mut()
            && root.set_split_ratio(split_id, ratio)
        {
            self.dirty = true;
        }
    }

    pub fn activate_in_leaf(&mut self, leaf_id: Uuid, item: DockItem) {
        if let Some(root) = self.root.as_mut()
            && let Some((items, active)) = root.find_leaf_mut(leaf_id)
            && items.contains(&item)
        {
            *active = item;
            self.focused_leaf = Some(leaf_id);
        }
    }

    #[allow(dead_code)]
    pub fn reorder_or_insert_in_leaf(
        &mut self,
        item: DockItem,
        target_leaf: Uuid,
        insert_index: usize,
    ) {
        self.reorder_or_insert_in_leaf_from(item, None, target_leaf, insert_index);
    }

    pub fn reorder_or_insert_in_leaf_from(
        &mut self,
        item: DockItem,
        source_leaf: Option<Uuid>,
        target_leaf: Uuid,
        insert_index: usize,
    ) {
        // Case 1: Reorder within the same leaf
        if source_leaf.is_none_or(|src| src == target_leaf)
            && let Some(root) = self.root.as_mut()
            && let Some((items, active)) = root.find_leaf_mut(target_leaf)
            && let Some(old_idx) = items.iter().position(|i| *i == item)
        {
            items.remove(old_idx);
            let adj = if old_idx < insert_index {
                insert_index.saturating_sub(1)
            } else {
                insert_index
            };
            let idx = adj.min(items.len());
            items.insert(idx, item);
            *active = item;
            self.focused_leaf = Some(target_leaf);
            self.dirty = true;
            return;
        }

        // Case 2: Move from another leaf / collapsed / floating and insert at `insert_index`
        self.collapsed.retain(|(i, _)| *i != item);
        self.floating.retain(|p| p.item != item);
        if let Some(root) = self.root.take() {
            let (next_root, _) = if let Some(src_leaf) = source_leaf {
                root.remove_item_in_leaf(src_leaf, item)
            } else {
                root.remove_item(item)
            };
            self.root = next_root;
        }
        if let Some(root) = self.root.as_mut()
            && let Some((items, active)) = root.find_leaf_mut(target_leaf)
        {
            if matches!(item, DockItem::Terminal(_)) {
                items.retain(|i| *i != DockItem::EmptyTerminal);
            }
            if item == DockItem::EmptyTerminal
                && items.iter().any(|i| matches!(i, DockItem::Terminal(_)))
            {
                self.focused_leaf = Some(target_leaf);
                self.dirty = true;
                return;
            }
            if !items.contains(&item) {
                let idx = insert_index.min(items.len());
                items.insert(idx, item);
            }
            *active = item;
            self.focused_leaf = Some(target_leaf);
            self.dirty = true;
        } else {
            self.dock_item(item, DropTarget::RootEdge(DropSide::Right));
        }
    }

    pub fn find_node(&self, leaf_id: Uuid) -> Option<&DockNode> {
        fn walk(node: &DockNode, target: Uuid) -> Option<&DockNode> {
            match node {
                DockNode::Leaf { id, .. } if *id == target => Some(node),
                DockNode::Leaf { .. } => None,
                DockNode::Split { first, second, .. } => {
                    walk(first, target).or_else(|| walk(second, target))
                }
            }
        }
        self.root.as_ref().and_then(|r| walk(r, leaf_id))
    }

    pub fn split_focused_terminal(&mut self, axis: SplitAxis, new_tab: Option<Uuid>) {
        let mut term_leaves = Vec::new();
        if let Some(root) = self.root.as_ref() {
            root.collect_terminal_leaf_ids(&mut term_leaves);
        }
        let target_leaf = self
            .focused_leaf
            .filter(|id| term_leaves.contains(id))
            .or_else(|| term_leaves.first().copied());
        let side = match axis {
            SplitAxis::Horizontal => DropSide::Right,
            SplitAxis::Vertical => DropSide::Bottom,
        };
        match new_tab {
            Some(tab_id) => {
                let item = DockItem::Terminal(tab_id);
                if let Some(leaf_id) = target_leaf {
                    self.dock_item(item, DropTarget::LeafEdge { leaf_id, side });
                } else {
                    self.dock_item(item, DropTarget::RootEdge(side));
                }
            }
            None => {
                if let Some(leaf_id) = target_leaf {
                    self.split_leaf_with_empty_terminal(leaf_id, side);
                } else {
                    self.dock_item(DockItem::EmptyTerminal, DropTarget::RootEdge(side));
                }
            }
        }
    }

    pub fn merge_all_terminals(&mut self, tab_ids: &[Uuid], active_tab: Option<Uuid>) {
        let mut term_leaves = Vec::new();
        if let Some(root) = self.root.as_ref() {
            root.collect_terminal_leaf_ids(&mut term_leaves);
        }
        if term_leaves.len() <= 1 {
            self.sync_terminals(tab_ids, active_tab);
            return;
        }
        let keep_leaf = self
            .focused_leaf
            .filter(|id| term_leaves.contains(id))
            .unwrap_or(term_leaves[0]);
        for leaf_id in term_leaves {
            if leaf_id == keep_leaf {
                continue;
            }
            let to_remove: Vec<DockItem> = match self.find_node(leaf_id) {
                Some(DockNode::Leaf { items, .. }) => items
                    .iter()
                    .copied()
                    .filter(|item| item.is_terminal())
                    .collect(),
                _ => Vec::new(),
            };
            for item in to_remove {
                self.remove_item_in_leaf(leaf_id, item);
            }
        }
        self.focused_leaf = Some(keep_leaf);
        self.sync_terminals(tab_ids, active_tab);
        self.dirty = true;
    }

    pub fn terminal_leaf_count(&self) -> usize {
        let mut leaves = Vec::new();
        if let Some(root) = self.root.as_ref() {
            root.collect_terminal_leaf_ids(&mut leaves);
        }
        leaves.len()
    }

    pub fn sync_terminals(&mut self, tab_ids: &[Uuid], active_tab: Option<Uuid>) {
        // 1. Ensure there is at least one terminal leaf
        let mut term_leaves = Vec::new();
        if let Some(root) = self.root.as_ref() {
            root.collect_terminal_leaf_ids(&mut term_leaves);
        }
        if term_leaves.is_empty() {
            let leaf = Self::make_terminal_leaf(tab_ids, active_tab);
            let leaf_id = match &leaf {
                DockNode::Leaf { id, .. } => *id,
                _ => unreachable!(),
            };
            self.root = match self.root.take() {
                None => Some(leaf),
                Some(existing) => {
                    Some(DockNode::split(SplitAxis::Horizontal, 0.26, existing, leaf))
                }
            };
            self.focused_leaf = Some(leaf_id);
            return;
        }

        // 2. Add any missing tab_ids to the focused terminal leaf (or first terminal leaf)
        //    BEFORE pruning stale tabs, so replacing the last tab in a leaf (e.g. closing the
        //    startup local shell when opening a quick session) preserves the leaf and layout.
        let target_leaf = self
            .focused_leaf
            .filter(|id| term_leaves.contains(id))
            .unwrap_or(term_leaves[0]);
        for &id in tab_ids {
            let item = DockItem::Terminal(id);
            if !self.is_docked(item)
                && let Some(root) = self.root.as_mut()
                && let Some((items, active)) = root.find_leaf_mut(target_leaf)
            {
                items.retain(|i| *i != DockItem::EmptyTerminal);
                items.push(item);
                if active_tab == Some(id) || *active == DockItem::EmptyTerminal {
                    *active = item;
                }
            }
        }

        // 3. Remove stale Terminal(id) entries that no longer exist in tab_ids.
        //    If removing a stale tab would eliminate the very last terminal leaf, replace it
        //    in-place with EmptyTerminal so the user's split axis, order, and ratio stay intact.
        let mut stale = Vec::new();
        fn collect_stale(node: &DockNode, tab_ids: &[Uuid], out: &mut Vec<DockItem>) {
            match node {
                DockNode::Leaf { items, .. } => {
                    for item in items {
                        if let DockItem::Terminal(id) = item
                            && !tab_ids.contains(id)
                        {
                            out.push(*item);
                        }
                    }
                }
                DockNode::Split { first, second, .. } => {
                    collect_stale(first, tab_ids, out);
                    collect_stale(second, tab_ids, out);
                }
            }
        }
        if let Some(root) = self.root.as_ref() {
            collect_stale(root, tab_ids, &mut stale);
        }
        for item in stale {
            term_leaves.clear();
            if let Some(root) = self.root.as_ref() {
                root.collect_terminal_leaf_ids(&mut term_leaves);
            }
            let leaf_id = self
                .root
                .as_ref()
                .and_then(|r| r.find_leaf_containing(item));
            let preserve_last_leaf = term_leaves.len() == 1
                && leaf_id.is_some_and(|id| {
                    matches!(
                        self.find_node(id),
                        Some(DockNode::Leaf { items, .. })
                            if items.iter().filter(|i| i.is_terminal()).count() == 1
                    )
                });
            if preserve_last_leaf {
                if let Some(id) = leaf_id
                    && let Some(root) = self.root.as_mut()
                    && let Some((items, active)) = root.find_leaf_mut(id)
                {
                    if let Some(slot) = items.iter_mut().find(|i| **i == item) {
                        *slot = DockItem::EmptyTerminal;
                    }
                    if *active == item {
                        *active = DockItem::EmptyTerminal;
                    }
                }
            } else if let Some(root) = self.root.take() {
                let (next, _) = root.remove_item(item);
                self.root = next;
            }
        }

        // 4. Refresh terminal leaf list after pruning
        term_leaves.clear();
        if let Some(root) = self.root.as_ref() {
            root.collect_terminal_leaf_ids(&mut term_leaves);
        }

        // 5. Ensure active_tab is selected in its leaf
        if let Some(active_id) = active_tab
            && let Some(leaf_id) = self
                .root
                .as_ref()
                .and_then(|r| r.find_leaf_containing(DockItem::Terminal(active_id)))
            && let Some(root) = self.root.as_mut()
            && let Some((_, active)) = root.find_leaf_mut(leaf_id)
            && active.is_terminal()
        {
            *active = DockItem::Terminal(active_id);
        }

        // 6. Keep focused_leaf valid
        let mut all_leaves = Vec::new();
        if let Some(root) = self.root.as_ref() {
            root.collect_leaf_ids(&mut all_leaves);
        }
        if self.focused_leaf.is_none_or(|id| !all_leaves.contains(&id)) {
            self.focused_leaf = term_leaves
                .first()
                .copied()
                .or_else(|| all_leaves.first().copied());
        }
    }

    pub fn switch_terminal_tab(&mut self, direction: isize) -> Option<Uuid> {
        let mut term_leaves = Vec::new();
        if let Some(root) = self.root.as_ref() {
            root.collect_terminal_leaf_ids(&mut term_leaves);
        }
        let leaf_id = self
            .focused_leaf
            .filter(|id| term_leaves.contains(id))
            .or_else(|| term_leaves.first().copied())?;
        let root = self.root.as_mut()?;
        let (items, active) = root.find_leaf_mut(leaf_id)?;
        let term_ids: Vec<Uuid> = items
            .iter()
            .filter_map(|item| match item {
                DockItem::Terminal(id) => Some(*id),
                _ => None,
            })
            .collect();
        if term_ids.is_empty() {
            return None;
        }
        let current = match *active {
            DockItem::Terminal(id) => term_ids.iter().position(|t| *t == id).unwrap_or(0),
            _ => 0,
        };
        let next_idx = (current as isize + direction).rem_euclid(term_ids.len() as isize) as usize;
        let next_id = term_ids[next_idx];
        *active = DockItem::Terminal(next_id);
        self.focused_leaf = Some(leaf_id);
        Some(next_id)
    }

    pub fn compute_rects(&self, bounds: Rect) -> (Vec<(Uuid, Rect)>, Vec<SplitHandle>) {
        let mut leaves = Vec::new();
        let mut handles = Vec::new();
        if let Some(root) = self.root.as_ref() {
            root.compute_layout(bounds, DOCK_GAP, &mut leaves, &mut handles);
        }
        (leaves, handles)
    }

    pub fn hit_test_drop(
        bounds: Rect,
        leaf_rects: &[(Uuid, Rect)],
        pointer: Pos2,
    ) -> Option<(DropTarget, Rect)> {
        if !bounds.contains(pointer) {
            return None;
        }
        // 1. Outer 16px root edge zones
        if pointer.x <= bounds.left() + ROOT_EDGE_MARGIN {
            let preview = Rect::from_min_max(
                bounds.min,
                Pos2::new(
                    bounds.left() + (bounds.width() * 0.25).max(160.0),
                    bounds.bottom(),
                ),
            );
            return Some((DropTarget::RootEdge(DropSide::Left), preview));
        }
        if pointer.x >= bounds.right() - ROOT_EDGE_MARGIN {
            let preview = Rect::from_min_max(
                Pos2::new(
                    bounds.right() - (bounds.width() * 0.25).max(160.0),
                    bounds.top(),
                ),
                bounds.max,
            );
            return Some((DropTarget::RootEdge(DropSide::Right), preview));
        }
        if pointer.y <= bounds.top() + ROOT_EDGE_MARGIN {
            let preview = Rect::from_min_max(
                bounds.min,
                Pos2::new(
                    bounds.right(),
                    bounds.top() + (bounds.height() * 0.28).max(120.0),
                ),
            );
            return Some((DropTarget::RootEdge(DropSide::Top), preview));
        }
        if pointer.y >= bounds.bottom() - ROOT_EDGE_MARGIN {
            let preview = Rect::from_min_max(
                Pos2::new(
                    bounds.left(),
                    bounds.bottom() - (bounds.height() * 0.28).max(120.0),
                ),
                bounds.max,
            );
            return Some((DropTarget::RootEdge(DropSide::Bottom), preview));
        }

        // 2. Per-leaf zones (28% edge, 44% center)
        for &(leaf_id, rect) in leaf_rects {
            if !rect.contains(pointer) {
                continue;
            }
            let rx = (pointer.x - rect.left()) / rect.width().max(1.0);
            let ry = (pointer.y - rect.top()) / rect.height().max(1.0);
            let d_left = rx;
            let d_right = 1.0 - rx;
            let d_top = ry;
            let d_bottom = 1.0 - ry;
            let min_edge = d_left.min(d_right).min(d_top).min(d_bottom);
            if min_edge <= LEAF_EDGE_FRACTION {
                let (side, preview) = if min_edge == d_left {
                    (
                        DropSide::Left,
                        Rect::from_min_max(rect.min, Pos2::new(rect.center().x, rect.bottom())),
                    )
                } else if min_edge == d_right {
                    (
                        DropSide::Right,
                        Rect::from_min_max(Pos2::new(rect.center().x, rect.top()), rect.max),
                    )
                } else if min_edge == d_top {
                    (
                        DropSide::Top,
                        Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.center().y)),
                    )
                } else {
                    (
                        DropSide::Bottom,
                        Rect::from_min_max(Pos2::new(rect.left(), rect.center().y), rect.max),
                    )
                };
                return Some((DropTarget::LeafEdge { leaf_id, side }, preview));
            }
            return Some((DropTarget::LeafCenter { leaf_id }, rect));
        }
        None
    }

    pub fn detect_edge_collapse(
        handle: &SplitHandle,
        new_ratio: f32,
    ) -> Option<(DockItem, EdgeSide)> {
        if handle.axis != SplitAxis::Horizontal {
            return None;
        }
        let width = handle.parent_rect.width().max(1.0);
        if let Some(item) = handle.first_is_single_tool
            && new_ratio * width < COLLAPSE_THRESHOLD_PX
        {
            return Some((item, EdgeSide::Left));
        }
        if let Some(item) = handle.second_is_single_tool
            && (1.0 - new_ratio) * width < COLLAPSE_THRESHOLD_PX
        {
            return Some((item, EdgeSide::Right));
        }
        None
    }
}

pub fn draw_drop_overlay(ui: &egui::Ui, target: DropTarget, preview_rect: Rect, accent: Color32) {
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("dock_drop_overlay"),
    ));
    painter.rect(
        preview_rect.shrink(2.0),
        CornerRadius::same(8),
        accent.gamma_multiply(0.16),
        Stroke::new(2.0, accent),
        StrokeKind::Inside,
    );
    let label = target.label();
    let font = egui::FontId::proportional(12.5);
    let galley = painter.layout_no_wrap(label.to_owned(), font, Color32::WHITE);
    let pill_size = galley.size() + Vec2::new(20.0, 10.0);
    let pill_rect = Rect::from_center_size(preview_rect.center(), pill_size);
    painter.rect_filled(pill_rect, CornerRadius::same(12), accent);
    painter.galley(
        pill_rect.center() - galley.size() * 0.5,
        galley,
        Color32::WHITE,
    );
}

pub fn draw_popout_hint(
    ui: &egui::Ui,
    viewport: Rect,
    pointer: Pos2,
    item: DockItem,
    accent: Color32,
) {
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("dock_popout_hint"),
    ));
    let label = if item == DockItem::CommandHistory {
        tr("松手弹出为独立窗口")
    } else {
        tr("松手弹出为浮窗")
    };
    let font = egui::FontId::proportional(12.5);
    let galley = painter.layout_no_wrap(label.to_owned(), font, Color32::WHITE);
    let pill_size = galley.size() + Vec2::new(22.0, 12.0);
    let safe = viewport.shrink(10.0);
    let half = pill_size * 0.5;
    let center = Pos2::new(
        pointer.x.clamp(
            safe.left() + half.x,
            (safe.right() - half.x).max(safe.left() + half.x),
        ),
        (pointer.y + 22.0).clamp(
            safe.top() + half.y,
            (safe.bottom() - half.y).max(safe.top() + half.y),
        ),
    );
    let pill_rect = Rect::from_center_size(center, pill_size);
    painter.rect_filled(pill_rect, CornerRadius::same(12), accent);
    painter.galley(
        pill_rect.center() - galley.size() * 0.5,
        galley,
        Color32::WHITE,
    );
}

pub fn draw_collapse_hint(
    ui: &egui::Ui,
    bounds: Rect,
    item: DockItem,
    side: EdgeSide,
    accent: Color32,
) {
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("dock_collapse_hint"),
    ));
    let side_text = match side {
        EdgeSide::Left => tr("左侧边缘"),
        EdgeSide::Right => tr("右侧边缘"),
    };
    let text = if crate::i18n::language() == rshell_core::config::Language::En {
        format!(
            "Release to collapse '{}' to the {}",
            item.title(),
            side_text
        )
    } else {
        format!("松开后「{}」将自动收起到{}", item.title(), side_text)
    };
    let font = egui::FontId::proportional(12.0);
    let galley = painter.layout_no_wrap(text, font, Color32::WHITE);
    let pill_size = galley.size() + Vec2::new(24.0, 12.0);
    let center = Pos2::new(bounds.center().x, bounds.bottom() - 28.0);
    let pill_rect = Rect::from_center_size(center, pill_size);
    painter.rect_filled(pill_rect, CornerRadius::same(14), accent);
    painter.galley(
        pill_rect.center() - galley.size() * 0.5,
        galley,
        Color32::WHITE,
    );
}

pub fn draw_edge_strip(
    ui: &mut egui::Ui,
    rect: Rect,
    side: EdgeSide,
    items: &[DockItem],
    card_bg: Color32,
    border: Stroke,
    accent: Color32,
) -> Option<DockItem> {
    let mut restored = None;
    ui.painter().rect(
        rect,
        CornerRadius::same(6),
        card_bg,
        border,
        StrokeKind::Inside,
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt(("dock_edge_strip", side as u8))
            .max_rect(rect.shrink2(Vec2::new(2.0, 6.0)))
            .layout(egui::Layout::top_down(egui::Align::Center)),
        |ui| {
            ui.set_clip_rect(rect);
            ui.spacing_mut().item_spacing.y = 6.0;
            for &item in items {
                let label = item.short_title();
                let btn = ui
                    .add_sized(
                        [rect.width() - 4.0, 48.0],
                        egui::Button::new(RichText::new(label).size(11.0))
                            .corner_radius(CornerRadius::same(5))
                            .sense(Sense::click_and_drag()),
                    )
                    .on_hover_text(
                        if crate::i18n::language() == rshell_core::config::Language::En {
                            format!(
                                "Click to restore '{}', or drag to dock into any pane",
                                item.title()
                            )
                        } else {
                            format!("点击还原「{}」，或按住拖放到任意分屏", item.title())
                        },
                    );
                if btn.drag_started() {
                    egui::DragAndDrop::set_payload(
                        ui.ctx(),
                        DockDragPayload {
                            item,
                            source_leaf: None,
                        },
                    );
                }
                if btn.hovered() {
                    ui.painter().rect_stroke(
                        btn.rect,
                        CornerRadius::same(5),
                        Stroke::new(1.0, accent),
                        StrokeKind::Inside,
                    );
                }
                if btn.clicked() {
                    restored = Some(item);
                }
            }
        },
    );
    restored
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_panel_preset_stacks_three_tools_in_left_column() {
        let tab = Uuid::new_v4();
        let ws = DockWorkspace::preset(LayoutPreset::ThreePanels, &[tab], Some(tab));
        assert!(ws.is_docked(DockItem::Sessions));
        assert!(ws.is_docked(DockItem::Sftp));
        assert!(ws.is_docked(DockItem::AiChat));
        assert!(ws.is_docked(DockItem::Terminal(tab)));
        assert_eq!(ws.active_preset(), Some(LayoutPreset::ThreePanels));

        let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 720.0));
        let (leaves, handles) = ws.compute_rects(bounds);
        assert_eq!(leaves.len(), 4);
        assert_eq!(handles.len(), 3);

        let rect_of = |item: DockItem| {
            let id = ws
                .root
                .as_ref()
                .unwrap()
                .find_leaf_containing(item)
                .unwrap();
            leaves.iter().find(|(lid, _)| *lid == id).unwrap().1
        };
        let r_sess = rect_of(DockItem::Sessions);
        let r_sftp = rect_of(DockItem::Sftp);
        let r_ai = rect_of(DockItem::AiChat);
        let r_term = rect_of(DockItem::Terminal(tab));

        // Left column has 3 vertically stacked panels
        assert!(r_sess.bottom() < r_sftp.top());
        assert!(r_sftp.bottom() < r_ai.top());
        assert!((r_sess.left() - r_sftp.left()).abs() < 1.0);
        assert!((r_sftp.left() - r_ai.left()).abs() < 1.0);
        // Right side has terminal
        assert!(r_ai.right() < r_term.left());
    }

    #[test]
    fn remove_and_prune_collapses_parent_split() {
        let tab = Uuid::new_v4();
        let mut ws = DockWorkspace::preset(LayoutPreset::Classic, &[tab], Some(tab));
        assert!(ws.remove_item(DockItem::Sessions));
        assert!(!ws.is_docked(DockItem::Sessions));
        assert!(matches!(ws.root, Some(DockNode::Leaf { .. })));
        assert_eq!(ws.active_preset(), Some(LayoutPreset::Focus));
    }

    #[test]
    fn dock_merge_and_split_roundtrip() {
        let tab = Uuid::new_v4();
        let mut ws = DockWorkspace::preset(LayoutPreset::Classic, &[tab], Some(tab));
        let sess_leaf = ws
            .root
            .as_ref()
            .unwrap()
            .find_leaf_containing(DockItem::Sessions)
            .unwrap();
        // Stack SFTP below Sessions
        ws.dock_item(
            DockItem::Sftp,
            DropTarget::LeafEdge {
                leaf_id: sess_leaf,
                side: DropSide::Bottom,
            },
        );
        // Stack AI below SFTP
        let sftp_leaf = ws
            .root
            .as_ref()
            .unwrap()
            .find_leaf_containing(DockItem::Sftp)
            .unwrap();
        ws.dock_item(
            DockItem::AiChat,
            DropTarget::LeafEdge {
                leaf_id: sftp_leaf,
                side: DropSide::Bottom,
            },
        );
        assert_eq!(ws.active_preset(), Some(LayoutPreset::ThreePanels));

        // Merge AI into SFTP leaf as a tab
        ws.dock_item(
            DockItem::AiChat,
            DropTarget::LeafCenter { leaf_id: sftp_leaf },
        );
        let merged_leaf = ws
            .root
            .as_ref()
            .unwrap()
            .find_leaf_containing(DockItem::AiChat)
            .unwrap();
        assert_eq!(merged_leaf, sftp_leaf);
        if let Some(DockNode::Leaf { items, active, .. }) = ws.find_node(sftp_leaf) {
            assert_eq!(items.len(), 2);
            assert_eq!(*active, DockItem::AiChat);
        } else {
            panic!("expected merged leaf");
        }
    }

    #[test]
    fn edge_collapse_restore_and_float() {
        let tab = Uuid::new_v4();
        let mut ws = DockWorkspace::preset(LayoutPreset::Classic, &[tab], Some(tab));
        ws.collapse_to_edge(DockItem::Sessions, EdgeSide::Left);
        assert!(ws.is_collapsed(DockItem::Sessions));
        assert!(!ws.is_docked(DockItem::Sessions));

        ws.restore_from_edge(DockItem::Sessions);
        assert!(!ws.is_collapsed(DockItem::Sessions));
        assert!(ws.is_docked(DockItem::Sessions));

        let float_rect = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(320.0, 420.0));
        ws.float_item(DockItem::AiChat, float_rect);
        assert!(ws.is_floating(DockItem::AiChat));
        ws.toggle_tool(DockItem::AiChat);
        assert!(!ws.is_floating(DockItem::AiChat));
    }

    #[test]
    fn hit_test_drop_distinguishes_root_edge_leaf_edge_and_center() {
        let tab = Uuid::new_v4();
        let ws = DockWorkspace::preset(LayoutPreset::Classic, &[tab], Some(tab));
        let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
        let (leaves, _) = ws.compute_rects(bounds);

        let (target, _) =
            DockWorkspace::hit_test_drop(bounds, &leaves, Pos2::new(5.0, 300.0)).unwrap();
        assert_eq!(target, DropTarget::RootEdge(DropSide::Left));

        let (target, _) =
            DockWorkspace::hit_test_drop(bounds, &leaves, Pos2::new(995.0, 300.0)).unwrap();
        assert_eq!(target, DropTarget::RootEdge(DropSide::Right));

        let term_leaf = ws
            .root
            .as_ref()
            .unwrap()
            .find_leaf_containing(DockItem::Terminal(tab))
            .unwrap();
        let term_rect = leaves.iter().find(|(id, _)| *id == term_leaf).unwrap().1;

        let (target, _) =
            DockWorkspace::hit_test_drop(bounds, &leaves, term_rect.center()).unwrap();
        assert_eq!(target, DropTarget::LeafCenter { leaf_id: term_leaf });

        let (target, _) = DockWorkspace::hit_test_drop(
            bounds,
            &leaves,
            Pos2::new(term_rect.center().x, term_rect.top() + 25.0),
        )
        .unwrap();
        assert_eq!(
            target,
            DropTarget::LeafEdge {
                leaf_id: term_leaf,
                side: DropSide::Top
            }
        );
    }

    #[test]
    fn config_roundtrip_preserves_tree_and_collapsed_without_tab_uuids() {
        let tab1 = Uuid::new_v4();
        let tab2 = Uuid::new_v4();
        let mut ws = DockWorkspace::preset(LayoutPreset::ThreePanels, &[tab1, tab2], Some(tab2));
        ws.collapse_to_edge(DockItem::AiChat, EdgeSide::Right);
        let cfg = ws.to_config();

        let tab3 = Uuid::new_v4();
        let restored = DockWorkspace::from_config(&cfg, &[tab3], Some(tab3));
        assert!(restored.is_docked(DockItem::Sessions));
        assert!(restored.is_docked(DockItem::Sftp));
        assert!(restored.is_collapsed(DockItem::AiChat));
        assert!(restored.is_docked(DockItem::Terminal(tab3)));
        assert!(!restored.is_docked(DockItem::Terminal(tab1)));
    }

    #[test]
    fn reorder_within_leaf_and_merge_back_from_split() {
        let tab1 = Uuid::new_v4();
        let tab2 = Uuid::new_v4();
        let tab3 = Uuid::new_v4();
        let mut ws = DockWorkspace::preset(LayoutPreset::Focus, &[tab1, tab2, tab3], Some(tab1));
        let leaf = ws
            .root
            .as_ref()
            .unwrap()
            .find_leaf_containing(DockItem::Terminal(tab1))
            .unwrap();

        // Reorder tab1 to the end
        ws.reorder_or_insert_in_leaf(DockItem::Terminal(tab1), leaf, 3);
        if let Some(DockNode::Leaf { items, active, .. }) = ws.find_node(leaf) {
            assert_eq!(
                items,
                &vec![
                    DockItem::Terminal(tab2),
                    DockItem::Terminal(tab3),
                    DockItem::Terminal(tab1),
                ]
            );
            assert_eq!(*active, DockItem::Terminal(tab1));
        } else {
            panic!("expected single leaf");
        }

        // Split tab3 to bottom, then merge tab3 back into original leaf at index 0
        ws.dock_item(
            DockItem::Terminal(tab3),
            DropTarget::LeafEdge {
                leaf_id: leaf,
                side: DropSide::Bottom,
            },
        );
        assert_eq!(ws.terminal_leaf_count(), 2);

        ws.reorder_or_insert_in_leaf(DockItem::Terminal(tab3), leaf, 0);
        assert_eq!(ws.terminal_leaf_count(), 1);
        if let Some(DockNode::Leaf { items, active, .. }) = ws.find_node(leaf) {
            assert_eq!(
                items,
                &vec![
                    DockItem::Terminal(tab3),
                    DockItem::Terminal(tab2),
                    DockItem::Terminal(tab1),
                ]
            );
            assert_eq!(*active, DockItem::Terminal(tab3));
        } else {
            panic!("expected merged single leaf");
        }
    }

    #[test]
    fn sync_terminals_preserves_custom_layout_when_replacing_or_clearing_last_tab() {
        let startup = Uuid::new_v4();
        let quick = Uuid::new_v4();
        let mut ws = DockWorkspace::default();
        ws.sync_terminals(&[startup], Some(startup));

        // Arrange custom vertical layout: Terminal on top (65%), Sessions on bottom (35%)
        ws.root = Some(DockNode::split(
            SplitAxis::Vertical,
            0.65,
            DockNode::leaf(
                vec![DockItem::Terminal(startup)],
                DockItem::Terminal(startup),
            ),
            DockNode::leaf(vec![DockItem::Sessions], DockItem::Sessions),
        ));

        // Replacing startup tab with a quick session tab must keep Vertical 0.65 layout
        ws.sync_terminals(&[quick], Some(quick));
        match ws.root.as_ref() {
            Some(DockNode::Split {
                axis,
                ratio,
                first,
                second,
                ..
            }) => {
                assert_eq!(*axis, SplitAxis::Vertical);
                assert!((*ratio - 0.65).abs() < 1e-4);
                assert!(first.contains(DockItem::Terminal(quick)));
                assert!(second.contains(DockItem::Sessions));
            }
            other => panic!("expected preserved vertical split, got {other:?}"),
        }

        // Clearing the last tab must also preserve Vertical 0.65 layout via EmptyTerminal
        ws.sync_terminals(&[], None);
        match ws.root.as_ref() {
            Some(DockNode::Split {
                axis,
                ratio,
                first,
                second,
                ..
            }) => {
                assert_eq!(*axis, SplitAxis::Vertical);
                assert!((*ratio - 0.65).abs() < 1e-4);
                assert!(first.contains(DockItem::EmptyTerminal));
                assert!(second.contains(DockItem::Sessions));
            }
            other => panic!("expected preserved vertical split on empty, got {other:?}"),
        }
    }

    #[test]
    fn close_empty_terminal_allowed_only_when_not_last_terminal_pane() {
        let tab = Uuid::new_v4();
        let mut ws = DockWorkspace::preset(LayoutPreset::Classic, &[tab], Some(tab));
        let tab_leaf = ws
            .root
            .as_ref()
            .unwrap()
            .find_leaf_containing(DockItem::Terminal(tab))
            .unwrap();
        assert!(!ws.can_close_empty_terminal(tab_leaf));

        // Split off an empty terminal pane: now 2 terminal panes, empty one can be closed
        assert!(ws.split_leaf_with_empty_terminal(tab_leaf, DropSide::Right));
        let empty_leaf = ws.focused_leaf.unwrap();
        assert_ne!(empty_leaf, tab_leaf);
        assert_eq!(ws.terminal_leaf_count(), 2);
        assert!(ws.can_close_empty_terminal(empty_leaf));

        assert!(ws.close_empty_terminal(empty_leaf));
        assert_eq!(ws.terminal_leaf_count(), 1);
        assert!(ws.is_docked(DockItem::Terminal(tab)));
        assert!(!ws.is_docked(DockItem::EmptyTerminal));
        assert_eq!(ws.focused_leaf, Some(tab_leaf));

        // With 0 real tabs and 2 empty terminal panes, closing one leaves the last unclosable
        ws.sync_terminals(&[], None);
        let first_empty = ws
            .root
            .as_ref()
            .unwrap()
            .find_leaf_containing(DockItem::EmptyTerminal)
            .unwrap();
        assert!(!ws.can_close_empty_terminal(first_empty));
        assert!(!ws.close_empty_terminal(first_empty));

        assert!(ws.split_leaf_with_empty_terminal(first_empty, DropSide::Right));
        let second_empty = ws.focused_leaf.unwrap();
        assert_ne!(second_empty, first_empty);
        assert_eq!(ws.terminal_leaf_count(), 2);
        assert!(ws.can_close_empty_terminal(first_empty));
        assert!(ws.can_close_empty_terminal(second_empty));

        assert!(ws.close_empty_terminal(second_empty));
        assert_eq!(ws.terminal_leaf_count(), 1);
        assert!(ws.find_node(first_empty).is_some());
        assert!(!ws.can_close_empty_terminal(first_empty));
        assert!(!ws.close_empty_terminal(first_empty));

        // Merged into a tool leaf alongside another terminal leaf: closes only EmptyTerminal
        let mut ws = DockWorkspace::preset(LayoutPreset::Classic, &[tab], Some(tab));
        let sess_leaf = ws
            .root
            .as_ref()
            .unwrap()
            .find_leaf_containing(DockItem::Sessions)
            .unwrap();
        ws.reorder_or_insert_in_leaf(DockItem::EmptyTerminal, sess_leaf, 1);
        assert_eq!(ws.terminal_leaf_count(), 2);
        assert!(ws.can_close_empty_terminal(sess_leaf));
        assert!(ws.close_empty_terminal(sess_leaf));
        assert_eq!(ws.terminal_leaf_count(), 1);
        assert!(ws.is_docked(DockItem::Sessions));
        assert!(!ws.is_docked(DockItem::EmptyTerminal));
    }

    #[test]
    fn splitting_and_dragging_multiple_empty_terminals_preserves_siblings() {
        let tab = Uuid::new_v4();
        let mut ws = DockWorkspace::preset(LayoutPreset::Focus, &[tab], Some(tab));
        let tab_leaf = ws.focused_leaf.unwrap();

        ws.split_focused_terminal(SplitAxis::Horizontal, None);
        let empty1 = ws.focused_leaf.unwrap();
        ws.split_focused_terminal(SplitAxis::Vertical, None);
        let empty2 = ws.focused_leaf.unwrap();
        assert_eq!(ws.terminal_leaf_count(), 3);
        assert_ne!(empty1, empty2);

        // Dragging empty2 onto the real terminal leaf removes only empty2 without leaving EmptyTerminal there
        ws.dock_item_from(
            DockItem::EmptyTerminal,
            Some(empty2),
            DropTarget::LeafCenter { leaf_id: tab_leaf },
        );
        assert_eq!(ws.terminal_leaf_count(), 2);
        assert!(ws.find_node(empty1).is_some());
        assert!(ws.find_node(empty2).is_none());
        if let Some(DockNode::Leaf { items, .. }) = ws.find_node(tab_leaf) {
            assert_eq!(items, &vec![DockItem::Terminal(tab)]);
        } else {
            panic!("expected tab leaf");
        }
    }

    #[test]
    fn reset_default_restores_classic_layout_and_clears_transient_panels() {
        let tab = Uuid::new_v4();
        let mut ws = DockWorkspace::preset(LayoutPreset::ThreePanels, &[tab], Some(tab));
        ws.collapse_to_edge(DockItem::Sftp, EdgeSide::Left);
        ws.float_item(
            DockItem::AiChat,
            Rect::from_min_size(Pos2::new(40.0, 40.0), Vec2::new(320.0, 420.0)),
        );
        ws.split_focused_terminal(SplitAxis::Horizontal, None);
        assert_eq!(ws.terminal_leaf_count(), 2);

        ws.reset_default(&[tab], Some(tab));
        assert_eq!(ws.active_preset(), Some(LayoutPreset::Classic));
        assert_eq!(ws.terminal_leaf_count(), 1);
        assert!(ws.is_docked(DockItem::Sessions));
        assert!(ws.is_docked(DockItem::Terminal(tab)));
        assert!(!ws.is_visible(DockItem::AiChat));
        assert!(!ws.is_visible(DockItem::Sftp));
        assert!(ws.collapsed.is_empty());
        assert!(ws.floating.is_empty());
        assert!(!ws.dirty);
    }
}
