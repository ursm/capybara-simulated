// A pointer's orientation (Pointer Events §4.1.3, "converting between tiltX / tiltY and altitudeAngle / azimuthAngle"):
// given either way — its tilts in degrees, or its altitude and azimuth in radians — the other pair converted from it,
// and, given neither, a pointer perpendicular to the surface (no tilt, an altitude of π/2, an azimuth of 0). A
// PointerEvent's constructor takes what its init gives (the bindings read the members). And the mouse pointer the driver
// plays — every gesture of it, a click, a right click, a double click, a hover, a drag (`MousePointer`) — and its pointer
// capture.

use std::f64::consts::{FRAC_PI_2, PI};

use crate::dom::{NodeData, NodeId, NodeKind, RealmArena, STATE_ACTIVE, STATE_HOVERED};
use crate::drag_and_drop::{inside, Drag, DraggedSelection, DropPlace};
use crate::input_value::ValueKey;
use crate::paint::{part_at, slid_to, thumb_of, ControlPart};
use crate::temporal_fields::is_temporal;
use crate::text_selection::Direction;

// [tiltX, tiltY, altitudeAngle, azimuthAngle] from an init's members (None for one not given).
pub(crate) fn orientation(tilt_x: Option<f64>, tilt_y: Option<f64>, altitude: Option<f64>, azimuth: Option<f64>) -> [f64; 4] {
    let tilted = tilt_x.is_some() || tilt_y.is_some();
    let angled = altitude.is_some() || azimuth.is_some();
    if tilted || !angled {
        let (tx, ty) = (tilt_x.unwrap_or(0.0), tilt_y.unwrap_or(0.0));
        if angled {
            return [tx, ty, altitude.unwrap_or(FRAC_PI_2), azimuth.unwrap_or(0.0)];
        }
        let (x, y) = (tx.to_radians(), ty.to_radians());
        let upright = tx.abs() == 90.0 || ty.abs() == 90.0;
        let azimuth = if tx == 0.0 {
            if ty > 0.0 { FRAC_PI_2 } else if ty < 0.0 { 3.0 * FRAC_PI_2 } else { 0.0 }
        } else if ty == 0.0 {
            if tx < 0.0 { PI } else { 0.0 }
        } else if upright {
            0.0
        } else {
            (y.tan().atan2(x.tan()) + 2.0 * PI) % (2.0 * PI)
        };
        let altitude = if upright {
            0.0
        } else if tx == 0.0 {
            FRAC_PI_2 - y.abs()
        } else if ty == 0.0 {
            FRAC_PI_2 - x.abs()
        } else {
            (1.0 / (x.tan().powi(2) + y.tan().powi(2)).sqrt()).atan()
        };
        return [tx, ty, altitude, azimuth];
    }
    let (altitude, azimuth) = (altitude.unwrap_or(FRAC_PI_2), azimuth.unwrap_or(0.0));
    let (x, y) = if altitude == 0.0 {
        // (…lying on the surface: a tilt of ±90° toward the azimuth's quadrant)
        let q = FRAC_PI_2;
        let x = if azimuth == q || azimuth == 3.0 * q { 0.0 } else if azimuth < q || azimuth > 3.0 * q { q } else { -q };
        let y = if azimuth == 0.0 || azimuth == 2.0 * q || azimuth == 4.0 * q { 0.0 } else if azimuth < 2.0 * q { q } else { -q };
        (x, y)
    } else {
        ((azimuth.cos() / altitude.tan()).atan(), (azimuth.sin() / altitude.tan()).atan())
    };
    // (…rounded as ECMAScript's Math.round does, a half up — to a `long`, which has no -0)
    let round = |v: f64| (v + 0.5).floor() + 0.0;
    [round(x.to_degrees()), round(y.to_degrees()), altitude, azimuth]
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "pointerOrientation", orientation_op);
    crate::dom::register(scope, ns, "pointerGesture", gesture_op);
    crate::dom::register(scope, ns, "pointerNext", next_op);
    crate::dom::register(scope, ns, "pointerHeld", held_op);
    crate::dom::register(scope, ns, "pointerIn", point_in_op);
    crate::dom::register(scope, ns, "pointerOutside", outside_op);
    crate::dom::register(scope, ns, "pointerInPage", in_page_op);
    crate::dom::register(scope, ns, "pointerLeaves", leaves_op);
    crate::dom::register(scope, ns, "pointerFinds", finds_op);
    crate::dom::register(scope, ns, "pointerStill", still_op);
    crate::dom::register(scope, ns, "setPointerCapture", set_capture_op);
    crate::dom::register(scope, ns, "releasePointerCapture", release_capture_op);
    crate::dom::register(scope, ns, "hasPointerCapture", has_capture_op);
    crate::dom::register(scope, ns, "setHovered", set_hovered_op);
}

// A document's hovered element (`:hover`), `el` or none: the one element of its realm that carries STATE_HOVERED (dom.rs
// `set_state`), whoever sets it — the pointer going over it, the driver's hover. A frame's document passes it up: what is
// hovered in it makes its container the parent document's, whose `:hover` chain matches it then (Chrome); and the hover
// leaving a container leaves its frame's document too. (Its focus is focus_update.rs's.)
pub(crate) fn set_hovered(arena: &mut RealmArena, doc: NodeId, el: Option<NodeId>) {
    let entered = arena.cur();
    hover(arena, doc, el);
    arena.enter(entered);
}
fn hover(arena: &mut RealmArena, doc: NodeId, el: Option<NodeId>) {
    let Some(realm) = arena.get(doc).filter(|d| d.kind == NodeKind::Document).map(|d| d.realm) else { return };
    let prev = arena.realm_state(realm).and_then(|st| st.hover);
    let arena = arena.enter(realm);
    if std::mem::take(&mut arena.hover_lost) {
        arena.note_observers();
    }
    if prev == el {
        return;
    }
    for (node, on) in [(prev, false), (el, true)] {
        if let Some(n) = node.filter(|&n| arena.is_element(n)) {
            let bits = arena.get(n).map_or(0, |d| d.state);
            arena.set_state(n, if on { bits | STATE_HOVERED } else { bits & !STATE_HOVERED });
        }
    }
    if el.is_some() {
        let container = arena.live_container(realm).and_then(|c| Some((arena.realm_document(arena.get(c)?.realm)?, c)));
        if let Some((parent, container)) = container {
            hover(arena, parent, Some(container));
        }
    }
    if let Some(left) = prev.and_then(|p| arena.frame_realm(p)).and_then(|r| arena.realm_document(r)) {
        hover(arena, left, None);
    }
}
// __dom.setHovered(doc, el) — `set_hovered`, null for none.
fn set_hovered_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let el = crate::dom::nid_arg(scope, &args, 1);
    set_hovered(&mut crate::dom::dom(scope).arena, doc, el);
}

// The page's mouse pointer — the one pointer the driver plays (Pointer Events: its `pointerId` 1, as Chrome's, a
// `pointerType` "mouse", primary) — and the gesture it is playing: what its buttons hold, what it is over, what it pressed,
// its PREVENT MOUSE EVENT flag (§11.1), its pointer capture, and the steps the gesture has yet to take. The bindings play
// a gesture (bridge.entry.js `playPointer`): they ask for it (`pointerGesture`) and then for each step in turn
// (`pointerNext`), telling the engine whether the event they fired was canceled, and they fire what they are told to — every
// decision of which event, at what, with which buttons and count, and whether at all, is made here.
#[derive(Default)]
pub(crate) struct MousePointer {
    // The buttons held (`buttons`' bits).
    buttons: u32,
    // What the pointer is over: what the driver aimed it at, whatever captures it.
    at: Option<NodeId>,
    // What the button held was pressed at (a click's target is shared with its release's: UI Events).
    pressed: Option<NodeId>,
    // …and what kind of input that was then, where it was one with something of its own to press.
    pressed_kind: Option<(NodeId, InputKind)>,
    // The PREVENT MOUSE EVENT flag (§11.1): set at a press whose `pointerdown` was canceled, cleared at the release —
    // which reads it as it was at its `pointerup` (`release_prevented`).
    prevented: bool,
    release_prevented: bool,
    // Whether the press's default action is prevented: its `pointerdown` or its `mousedown` canceled.
    press_prevented: bool,
    // The pending pointer capture target override and the pointer capture target override (§10.1).
    pending_capture: Option<NodeId>,
    capture: Option<NodeId>,
    // Whether the pointer was canceled (`CANCEL`): its own boundary events left what it was over, and enter anew what it
    // is next over — the mouse's, which no cancellation is of, go on from what is hovered.
    canceled: bool,
    // The gesture being played: its phases yet to plan (`MOVE` | `PRESS` | `RELEASE` | `CANCEL`), its button and click
    // count, the realm it plays in, its steps planned, and the event the bindings were last handed.
    phases: u32,
    button: u32,
    detail: u32,
    cid: i32,
    steps: std::collections::VecDeque<Step>,
    last: Option<&'static str>,
    // Whether the default action of the press held was prevented — which a later gesture's move, that may begin a drag
    // of what was pressed, still reads — how the driver has it dragged (`NO_DRAG`, `FORCE_DRAG`, neither), and whether
    // a drag of it was begun already: one press begins one.
    held_prevented: bool,
    drag_mode: u32,
    drag_begun: bool,
    begin_only: bool,
    into_frame: bool,
    still: bool,
    // Where the pointer is, in its viewport, and where the press held was made, in the realm it was made in — a frame's,
    // which the pointer is in until its release (`holder`).
    point: (f64, f64),
    // …and where that is in the outermost document around, by that one's realm: where a still pointer stays (`still_op`).
    place: Option<(i32, [f64; 2])>,
    // …where that was as the pointer last moved, and how far its move being played took it from there (`movementX` /
    // `movementY`: Pointer Lock): 0 of the first there is.
    moved_to: Option<(i32, [f64; 2])>,
    movement: [f64; 2],
    press_point: (f64, f64),
    press_cid: i32,
    // The elements the primary button's press was in as it was made, innermost first — in the flat tree: what is slotted
    // into a draggable element of a shadow tree is dragged with it.
    press_path: Vec<NodeId>,
    // Whether a drag took the press (the pointer canceled): its release is none of the page's.
    taken_by_drag: bool,
    // The drag the pointer is making (drag_and_drop.rs), its `dragstart` not canceled — or one from outside the page —
    // and whether the gesture's release is its end.
    pub(crate) drag: Option<Drag>,
    // A drag given up (`plan_abandon`), off the pointer while its last events are dispatched: one whose listener never
    // returns is let go of as the next gesture begins (`end_drag_silently`).
    ending: Option<Drag>,
    // What the primary button's press was on that keeps it from being a drag (`press_holds`): a text control's border,
    // and the editor whose text it may be on — asked only as a drag would begin (`Step::ReadText`), the text geometry
    // made current for it then and not at every press.
    press_kept: Option<NodeId>,
    press_editor: Option<NodeId>,
    reading: Option<NodeId>,
    // What the press sets the caret for, handed out to be answered once the text geometry is current, and its selecting
    // of text since, where it placed one.
    placing: Option<Placing>,
    // Whether the focus of the press moved the selection: the caret it put in the editing host is none Shift extends from.
    focus_selected: bool,
    selecting: Option<Selecting>,
    // …and the text control pressed, as its value is selected in (`ControlPress`).
    in_control: Option<ControlPress>,
    // …or what is selected in the document that the press is on, which it leaves so.
    on_selection: Option<PressedSelection>,
    // …the number field its spinner stepped, whose change the release commits.
    spun: Option<NodeId>,
    // …the range whose thumb the press holds, until its release,
    sliding: Option<Sliding>,
    // …that thumb as long as it was before the press made it `:active` (`Step::Grip`).
    grip: Option<f64>,
    // …and what the press is on in a control besides its text, taken before the page hears of it.
    on_part: Option<(NodeId, ControlPart)>,
    pressed_at: u32,
    // …on its text, not beside it nor on its border: where what is selected of it is dragged from.
    pressed_text: bool,
    // The modifier keys held (keys.rs's bits), and the `<option>` a WebDriver element click is of: what a press selects in
    // a list box (list_box.rs).
    held: u32,
    aimed: Option<NodeId>,
    // Whether the secondary button's press is still to open its context menu.
    menu_due: bool,
    // Where the press opened a customizable select's picker, whose release there picks nothing of it (Chrome).
    opened_at: Option<(f64, f64)>,
    // The list box a press is selecting in, until its release tells the page of it (`Step::NotifyPicked`), and whether the
    // `mousemove` and the `mouseup` that extend the selection and end it were canceled.
    picking: Option<Picking>,
    move_canceled: bool,
    release_canceled: bool,
    // Whether the release's `click` fired and was not canceled: what its default action (`Step::ClickOption`) asks.
    clicked: bool,
    // The drag step last handed out, to be answered: a drag to begin (its source), a DND event (its type and target).
    beginning: Option<(NodeId, bool)>,
    last_drag: Option<(&'static str, NodeId)>,
}

// A press's selecting in a list box: the select, and its options selected as it was pressed — a release that finds others
// selected fires its `input` and `change` (Chrome; Firefox fires them for a drag back to where it began too).
struct Picking {
    select: NodeId,
    before: Vec<NodeId>,
}

// A press's selecting of text: the editing host pressed, none in the page's own text, and the place it has come to.
#[derive(Clone, Copy)]
struct Selecting {
    host: Option<NodeId>,
    at: (NodeId, u32),
}
// A press on what is selected in the document, its text or an image in it: left selected, to be dragged, until the release sets
// the caret there (Chrome, Firefox). The node pressed — a text, or the image — the place there, and the selection's start and end.
#[derive(Clone, Copy)]
struct PressedSelection {
    node: NodeId,
    at: (NodeId, u32),
    range: [(NodeId, u32); 2],
}
// What the caret is placed for: a press — in the editing host pressed, or none — or a move of it that selects; or either
// in the value of the text control pressed. (…`Selected`: a press that places none, which may be on what is selected.)
#[derive(Clone, Copy, PartialEq)]
enum Placing {
    Selected,
    Press(Option<NodeId>),
    Drag,
    PressControl(NodeId),
    DragControl(NodeId),
}
// A press in a text control: whether the control had focus before it, and what the press came to there.
#[derive(Clone, Copy)]
struct ControlPress {
    control: NodeId,
    had_focus: bool,
    selecting: InControl,
}
#[derive(Clone, Copy)]
enum InControl {
    Nothing,
    // The selection begun: the offsets a move of it selects from — a caret's two the same, a double click's its word's.
    From(u32, u32),
    // A press in what is selected — from, to — leaves that selected, to be dragged; the release sets the caret there, where it
    // is selected still.
    Collapse(u32, (u32, u32)),
}

// A gesture's phases: the pointer moved to its target, a button pressed there, and released — or canceled, the user
// agent taking the pointer for a drag of its own (HTML's drag-and-drop processing model, drag_and_drop.rs).
pub(crate) const MOVE: u32 = 1;
pub(crate) const PRESS: u32 = 2;
pub(crate) const RELEASE: u32 = 4;
pub(crate) const CANCEL: u32 = 8;
// …and, of a press, how the driver has what it presses dragged, where it knows better than the press says (Capybara's
// `html5:`): never by the drag-and-drop model, the pointer the page's throughout; or by the model whatever is pressed,
// draggable or not, its default action prevented or not.
pub(crate) const NO_DRAG: u32 = 16;
pub(crate) const FORCE_DRAG: u32 = 32;
// How far from where it was pressed the pointer is before a drag begins — the distance, not the path: out and back
// within it is a click. HTML leaves when a drag starts to the platform's conventions; Chrome begins one at 4 CSS
// pixels, Firefox at 5, and a press, a move of 0–3 pixels and a release is a click in both (real input, 2026-12-09).
// Chrome's, the smaller.
const DRAG_THRESHOLD: f64 = 4.0;
// …and, of a gesture, that the press held is given up with no release: a command that failed part-way. A drag it was
// making ends as one the user cancels does (HTML, "the drag-and-drop operation was canceled": `dragleave` at the current
// target element, `dragend` at the source node), and no button is held from then on.
pub(crate) const ABANDON: u32 = 128;
// …and, of a move, that a drag it begins waits for the pointer's next move to iterate: the driver settles the page
// between the two, as the time between a user's `dragstart` and the first `drag` does (what a page schedules at
// `dragstart` — SortableJS's ghost class, from a timer — has run before anything is dragged over).
pub(crate) const BEGIN_ONLY: u32 = 64;
// …and that it is over a frame's document, whose move it is: the container is entered, and has no `pointermove` or
// `mousemove` of its own (Chrome 159, Firefox 162).
pub(crate) const INTO_FRAME: u32 = 256;
// …and that the pointer leaves the document, a frame's, for one around it (`plan_leave`).
pub(crate) const LEAVE: u32 = 512;
// …and that the secondary button's press opens its context menu there, its own document gone before it did (`menu_due`).
pub(crate) const MENU: u32 = 1024;
// …and, of a move, that the pointer has not moved, what is under it has: its boundary events alone.
pub(crate) const STILL: u32 = 2048;
// What a gesture's end answers: whether its press's default action was prevented, and whether the pointer is making a
// drag.
pub(crate) const DRAGGING: u32 = 2;
// What a gesture's end answers: whether its press's default action was prevented.
pub(crate) const PRESS_PREVENTED: u32 = 1;

// A step of a gesture, as the bindings take it: an event to fire, or a default action of the press.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Fire(Fire),
    // The hovered element (`:hover`) of the document it is in, and the element being activated (`:active`), which the
    // engine sets.
    Hover(NodeId),
    // …none hovered in the document of the element, a frame's the pointer left.
    Unhover(NodeId),
    Active(Option<NodeId>),
    // A press's default actions, none where it was prevented: the focus moved (focus.rs `press_target`), the caret set in
    // the editing host pressed (`Caret`, the element pressed as it is planned, its editing host as it is handed out — the
    // text geometry made current for it, and the caret placed as the engine finds it there, `Collapse`, or
    // `CollapseOutside` a selection it is in) — or in the page's text pressed (`takes_caret`), the selection extended
    // to it with Shift held (`PressExtend`) — and — a second press of the primary button — the word there selected. A
    // move of a press that placed one extends the selection to what it is over (`Select`, `Extend`).
    Focus(NodeId),
    Caret(NodeId),
    Collapse(NodeId, u32),
    CollapseOutside(NodeId, u32),
    // …at the release of a press in what is selected, where it still is (`PressedSelection`); and what is selected asked, of a
    // press where no caret is placed: a link's, an image's.
    CollapseSelected(NodeId, u32),
    Selected(NodeId),
    Extend(NodeId, u32),
    PressExtend(NodeId, u32),
    Select(NodeId),
    Word(NodeId),
    // …or, in a text control's value: the place pressed, taken before the page hears of the press, the selection extended as
    // that press moves (`true`; `place_in_control`), a caret set at its release (`ControlCaret`) — and what the engine selected told the
    // page, with a `select` where that is some text (`ControlSelected`).
    Control(NodeId, bool),
    // …a press on a half of a number field's spinner, which steps it up or down (Chrome, Firefox).
    Spin(NodeId, bool),
    // …and its `change` at the release: HTML's explicit commit, "when the user let go of the knob" (Chrome; Firefox's at the
    // press).
    CommitSpin(NodeId),
    // …a press on a range (`true`) or a move of it, which slides its thumb there, and its `change` at the release, of a
    // value that is another than before the press (Chrome, Firefox).
    Slide(NodeId, bool),
    // …a press's look at the thumb of the range pressed, ahead of its `:active` (Chrome, Firefox).
    Grip(NodeId),
    CommitSlide(NodeId),
    ControlCaret(NodeId, u32, (u32, u32)),
    ControlSelected(NodeId, bool),
    // What the pointer does to a select's options, which the engine does (`option_step`): a press selects in a list box, a
    // move of it held extends that to the option it is over, and a click picks the option of a select of base appearance —
    // none where the click was canceled or never fired (`clicked`). The bindings show what that changed.
    PressOption(NodeId),
    DragOption(NodeId),
    ClickOption(NodeId),
    // …a press on a customizable select opens or closes its picker, whose option a release picks, closing it (pickers.rs).
    PressPicker(NodeId),
    ReleaseOption(NodeId),
    ClosePicker(NodeId),
    // …and the select's `input` and `change`: as a release ends a press's selecting (`picking`), or the select given.
    NotifyPicked(Option<NodeId>),
    // A drag of the source node to begin, or of the selection it is in: the bindings make its DataTransfer and hand it over
    // (`begin_drag`)…
    DragBegin(NodeId, bool),
    // …or, of a press that may be on an editor's text, the text geometry to make current first, which the engine reads
    // it off (`next_op`).
    ReadText(NodeId),
    // "Fire a DND event" (HTML): its type, its target and its related target.
    Drag(&'static str, NodeId, Option<NodeId>),
    // …and the default action of a `drop` in what the user edits: the drag's data inserted there (`DropPlace`).
    Insert(DropPlace),
    // The drag over: its store no longer its DataTransfer's.
    DragEnd,
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fire {
    ty: &'static str,
    pointer: bool,
    target: NodeId,
    related: Option<NodeId>,
    button: i32,
    buttons: u32,
    detail: u32,
    when: When,
}
// Whether a planned event is still fired as its turn comes: always; where its target is in a document yet (a boundary
// event at a node a listener of one before it took out of the document goes nowhere — Chrome); where the PREVENT MOUSE
// EVENT flag does not hold back a compatibility mouse event (§11.1 — a release's as it was at its `pointerup`), and a
// press's or a release's not where its target is withheld from clicks — a disabled form control, and what a disabled
// button holds, get the pointer's `pointerdown` and `pointerup` and no `mousedown` or `mouseup` (Chrome and Firefox,
// real input, 2026-12-09: a disabled button, input, select and textarea, a span in a disabled button, an input in a
// disabled fieldset; their moves and boundary events, mouse ones too, fire as at any element); a click where its target
// is in a document and the click is not withheld from it (HTML: a disabled form control, and what a disabled button
// holds, get none: activation.rs `click_withheld` — an `auxclick` and a `contextmenu` they get, as in Chrome; Firefox
// fires neither).
#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    Always,
    Connected,
    Compat,
    Press,
    CompatRelease,
    Click,
}

// The bit of `buttons` a `button` holds (UI Events: primary 1, auxiliary 4, secondary 2, back 8, forward 16).
fn button_bit(button: u32) -> u32 {
    match button {
        0 => 1,
        1 => 4,
        2 => 2,
        b => 1 << b.min(31),
    }
}

impl MousePointer {
    // The pointer moved to `place`: by how far, in whole pixels, as the events' screen coordinates are — of the same page's
    // viewport.
    fn note_movement(&mut self) {
        let before = std::mem::replace(&mut self.moved_to, self.place);
        self.movement = match (before, self.place) {
            (Some((was, from)), Some((is, to))) if was == is => [0, 1].map(|axis| to[axis].floor() - from[axis].floor()),
            _ => [0.0; 2],
        };
    }
    fn fire(&mut self, ty: &'static str, target: NodeId, related: Option<NodeId>, button: i32, detail: u32, when: When) {
        let pointer = !ty.starts_with("mouse") && ty != "dblclick";
        let buttons = self.buttons;
        self.steps.push_back(Step::Fire(Fire { ty, pointer, target, related, button, buttons, detail, when }));
    }

    // The capture of an element whose document is gone, its frame removed or navigated away: none, and nothing left to be
    // told — nor is a range in one slid any more.
    fn lose_capture_of_gone(&mut self, arena: &RealmArena) {
        let stands = |c: &NodeId| arena.get(*c).is_some_and(|n| arena.navigables.fully_active(n.realm));
        self.capture = self.capture.filter(stands);
        self.pending_capture = self.pending_capture.filter(stands);
        self.sliding = self.sliding.take().filter(|s| stands(&s.control));
    }
    // "Process pending pointer capture" (§10.4), before a pointer event: the override lost where the pending one is not it,
    // the pending one got where it is not the override — the events of the pointer event that runs them (its button, the
    // buttons held) — and the pending one the override. An override no longer in a document loses it at its document
    // (§10.5: "lostpointercapture … SHOULD be fired at the document"), a pending one that left is dropped. The element that
    // got it, for the boundary events to it to go first (Chrome and Firefox).
    fn process_pending_capture(&mut self, arena: &RealmArena, button: i32) -> Option<NodeId> {
        if let Some(c) = self.capture.filter(|&c| !arena.is_connected(c)) {
            if let Some(doc) = arena.get(c).and_then(|n| arena.realm_document(n.realm)) {
                self.fire("lostpointercapture", doc, None, button, 0, When::Always);
            }
            self.capture = None;
        }
        if self.pending_capture.is_some_and(|c| !arena.is_connected(c)) {
            self.pending_capture = None;
        }
        // (…nor is a range slid that a listener has disabled, or left with no box: Chrome, Firefox)
        if self.slid().is_some_and(|control| !slides(arena, control)) {
            self.sliding = None;
        }
        if let Some(lost) = self.capture.filter(|&c| Some(c) != self.pending_capture) {
            self.fire("lostpointercapture", lost, None, button, 0, When::Connected);
        }
        let got = self.pending_capture.filter(|&p| Some(p) != self.capture);
        self.capture = self.pending_capture;
        got
    }

    // The pointer going over `to` from `from` (the hovered element, where it is in a document): the hovered element `to`,
    // the pointer's boundary events — out at the element left and leave at each it leaves, innermost first, then over at
    // `to` and enter at each it enters, outermost first, the other side their related target — then `got`'s capture,
    // then the same of the compatibility mouse events (Pointer Events; Chrome, measured). `mouse` false: the pointer's
    // alone, its mouse events catching up later (a capture released: `plan_release`). Where what it was over was taken out
    // of the document, `from` its parent since (`hover_lost`), no out at that, and an over at `to` though it is that parent
    // (Chrome 159 and Firefox 162, 2026-12-28).
    fn boundaries(&mut self, arena: &RealmArena, from: Option<NodeId>, to: NodeId, got: Option<NodeId>, mouse: bool) {
        // (…none onto a node no document holds: nothing is hovered that is not in one)
        let lost = arena.hover_lost && from.is_some();
        let moved = (from != Some(to) || lost) && arena.is_connected(to);
        let (leave, enter) = if moved { crate::event_path::hover_chains(arena, from, Some(to)) } else { Default::default() };
        if moved {
            self.steps.push_back(Step::Hover(to));
        }
        // (…a canceled pointer's own are back from nowhere: Chrome's `pointerover` at what a drag was let go over, the
        // mouse's `mouseout` at what it hovered when the drag began following)
        if std::mem::take(&mut self.canceled) && arena.is_connected(to) {
            let (_, enter) = crate::event_path::hover_chains(arena, None, Some(to));
            self.boundary_events(None, to, &[], &enter, ["pointerout", "pointerleave", "pointerover", "pointerenter"], -1, false);
        } else if moved {
            self.boundary_events(from, to, &leave, &enter, ["pointerout", "pointerleave", "pointerover", "pointerenter"], -1, lost);
        }
        if let Some(got) = got {
            self.fire("gotpointercapture", got, None, -1, 0, When::Connected);
        }
        if moved && mouse {
            self.boundary_events(from, to, &leave, &enter, ["mouseout", "mouseleave", "mouseover", "mouseenter"], 0, lost);
        }
    }
    // The pointer leaving the document `from` is hovered in, a frame's, for one around it: out at the element and leave at
    // each it leaves, the pointer's and then the mouse's, with no related target, that being of another document (Chrome 159
    // and Firefox 162) — once the drag it is making is over, where it is making one.
    fn plan_leave(&mut self, arena: &RealmArena, hovered: Option<NodeId>) {
        let Some(from) = hovered.filter(|_| self.drag.is_none()) else { return };
        let (leave, _) = crate::event_path::hover_chains(arena, Some(from), None);
        self.steps.push_back(Step::Unhover(from));
        for (out, left, button) in [("pointerout", "pointerleave", -1), ("mouseout", "mouseleave", 0)] {
            if !arena.hover_lost {
                self.fire(out, from, None, button, 0, When::Connected);
            }
            for &el in &leave {
                self.fire(left, el, None, button, 0, When::Connected);
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn boundary_events(&mut self, from: Option<NodeId>, to: NodeId, leave: &[NodeId], enter: &[NodeId], [out, left, over, entered]: [&'static str; 4], button: i32, lost: bool) {
        if let Some(from) = from {
            if !lost {
                self.fire(out, from, Some(to), button, 0, When::Connected);
            }
            for &el in leave {
                self.fire(left, el, Some(to), button, 0, When::Connected);
            }
        }
        self.fire(over, to, from, button, 0, When::Connected);
        for &el in enter {
            self.fire(entered, el, from, button, 0, When::Connected);
        }
    }

    // What the pointer is over as far as its events go: its capture's target, else what it is at.
    fn target(&self) -> Option<NodeId> {
        self.capture.or_else(|| self.slid()).or(self.at)
    }
    // …the range whose thumb it holds, which has its events wherever it goes (Chrome, Firefox).
    fn slid(&self) -> Option<NodeId> {
        self.sliding.as_ref().map(|s| s.control)
    }

    // A move to what it is at: the boundary events where that is not what was hovered, then `pointerrawupdate` — in a
    // secure context, whose alone it is, and where something has listened to it — `pointermove` and its `mousemove`. A move
    // with no button changed reports -1 as the pointer's button, 0 as the mouse's (Chrome, Firefox).
    // A pointer making a drag fires none of its own: its move is an iteration of the drag-and-drop processing model
    // (`plan_iteration`). And a move with the primary button held on what can be dragged begins a drag, once its own
    // events are fired (Chrome and Firefox fire the `pointermove` and the `mousemove` before `dragstart`).
    fn plan_move(&mut self, arena: &RealmArena, hovered: Option<NodeId>) {
        // (…a frame dragged over hears nothing of it, its document does: Chrome 159, Firefox 162, 2026-12-29)
        if self.drag.is_some() {
            if !self.into_frame {
                self.plan_iteration();
            }
            return;
        }
        let got = self.process_pending_capture(arena, -1);
        let Some(target) = self.target() else { return };
        self.boundaries(arena, hovered, target, got, true);
        if self.into_frame || self.still {
            return;
        }
        if arena.listener_types.heard("pointerrawupdate") && arena.secure_context(self.cid) {
            self.fire("pointerrawupdate", target, None, -1, 0, When::Always);
        }
        self.fire("pointermove", target, None, -1, 0, When::Always);
        self.fire("mousemove", target, None, 0, 0, When::Compat);
        if let Some(control) = self.slid() {
            self.move_canceled = false;
            self.steps.push_back(Step::Slide(control, false));
        }
        if let Some(source) = self.dragged_selection(arena) {
            self.drag_begun = true;
            self.steps.push_back(Step::DragBegin(source, true));
        } else if let Some(source) = self.drag_source(arena) {
            self.drag_begun = true;
            self.steps.push_back(if self.press_editor.is_some() { Step::ReadText(source) } else { Step::DragBegin(source, false) });
        }
        // (…a press in a list box that began a drag selects no further, its `dragstart` canceled or not: Chrome, Firefox)
        if let Some(at) = self.at.filter(|_| self.picking.is_some() && !self.drag_begun) {
            self.move_canceled = false;
            self.steps.push_back(Step::DragOption(at));
        }
        // (…over a frame's document a press outside it selects no further: Chrome, Firefox)
        let selects = self.buttons & 1 != 0 && !self.drag_begun && self.cid == self.press_cid && self.sliding.is_none();
        if let Some(at) = self.at.filter(|_| self.selecting.is_some() && selects) {
            self.steps.push_back(Step::Select(at));
        }
        let moved = self.past_threshold();
        // (…and nothing of a control in what is draggable, pressed on its border: Chrome 159, which drags, and Firefox 162, which
        // doesn't, 2026-12-29)
        let held_back = self.press_kept.is_some() && self.press_path.iter().any(|&n| crate::reflect::draggable(arena, n));
        if let Some(press) = self.in_control.as_mut().filter(|_| selects && !held_back) {
            match press.selecting {
                InControl::From(..) => self.steps.push_back(Step::Control(press.control, true)),
                // (…what is selected dragged off, no caret set at the release: Chrome, Firefox)
                InControl::Collapse(..) if moved => press.selecting = InControl::Nothing,
                _ => {}
            }
        }
    }

    // The caret where the text control focused was pressed (`pressed_at`), the selection extended to there with Shift held, a
    // second press's word: none in a control a focus listener moved the focus off (Chrome) or selected some of (Chrome,
    // Firefox). (Chrome and Firefox, real input, 2026-12-25 — where they part: a double click between words selects the one
    // before, Firefox; Shift extends nothing in a control the press focused, Chrome; a caret a focus listener set is moved,
    // Chrome.)
    fn press_in_control(&mut self, arena: &mut RealmArena) -> Option<Step> {
        let ControlPress { control, had_focus, .. } = self.in_control?;
        let selected_since = arena.focusing_control.take().is_some_and(|(_, set)| set);
        if crate::focus::document_focus(arena, control) != Some(control) {
            return None;
        }
        // (…in the value as the press's listeners left it)
        let at = self.pressed_at.min(arena.get(control).map_or(0, |n| arena.relevant_value_len(n)));
        let (selected, _) = arena.text_selection(control);
        let ranged = selected.start != selected.end;
        let from = if ranged && !had_focus && selected_since {
            return None;
        } else if had_focus && self.held & crate::keys::SHIFT != 0 {
            let anchor = if selected.direction == Direction::Backward { selected.end } else { selected.start };
            (anchor, anchor)
        } else if self.button == 0 && self.detail == 2 {
            arena.word_in_control(control, at)
        } else if had_focus && ranged && (selected.start..=selected.end).contains(&at) {
            // (…another button's a context menu's to act on)
            if let (0, Some(press)) = (self.button, &mut self.in_control) {
                press.selecting = InControl::Collapse(at, (selected.start, selected.end));
            }
            return None;
        } else {
            (at, at)
        };
        if let Some(press) = &mut self.in_control {
            press.selecting = InControl::From(from.0, from.1);
        }
        // (…a press that focused the control tells the page of the caret it leaves where it was too, which the focus did not
        // tell of — caret_moves.rs `focusCaret`: Chrome)
        self.select_in_control(arena, control, from, at).or_else(|| (!had_focus).then_some(Step::ControlSelected(control, false)))
    }
    // …and the selection of `control` from `from` to `at`: the step that tells the page, where it is another (a caret's
    // direction none of it: Chrome, Firefox).
    fn select_in_control(&self, arena: &mut RealmArena, control: NodeId, from: (u32, u32), at: u32) -> Option<Step> {
        let (was, _) = arena.text_selection(control);
        let now = arena.select_in_control(control, from, at);
        let ranged = now.start != now.end;
        let same = (was.start, was.end) == (now.start, now.end) && (!ranged || was.direction == now.direction);
        (!same).then_some(Step::ControlSelected(control, ranged))
    }

    // Whether the pointer is far enough from where it was pressed to be dragging.
    fn past_threshold(&self) -> bool {
        (self.point.0 - self.press_point.0).hypot(self.point.1 - self.press_point.1) >= DRAG_THRESHOLD
    }

    // Whether a move may begin a drag: the primary button held, no drag of that press begun, and the pointer `DRAG_THRESHOLD`
    // from where it was pressed. A move that is only a move pays one test.
    fn may_drag(&self) -> bool {
        self.buttons & 1 != 0 && !self.drag_begun && self.drag_mode != NO_DRAG && self.past_threshold()
    }
    // The source node of the drag of a selection a move begins, the press having been on what is selected: the text or the image
    // pressed (HTML: "the Text node that the user started the drag on"), or the control whose value it is — none of a
    // password's (Firefox; Chrome has the `dragstart` and no more) — before what of it is draggable (HTML: "If the drag
    // operation was invoked on a selection, then it is the selection that is being dragged", and Firefox; Chrome drags a
    // draggable element all the same).
    fn dragged_selection(&self, arena: &RealmArena) -> Option<NodeId> {
        if self.drag_mode == FORCE_DRAG || !self.may_drag() || self.held_prevented || self.sliding.is_some() {
            return None;
        }
        let in_control = self.in_control.filter(|press| matches!(press.selecting, InControl::Collapse(..))).map(|press| press.control);
        let control = in_control.filter(|&c| self.pressed_text && arena.get(c).is_some_and(|n| !arena.is_password(n)));
        control.or(self.on_selection.map(|on| on.node)).filter(|&n| arena.is_connected(n))
    }
    // The source node of the drag a move begins: none unless the primary button is held, no drag of that press was
    // begun, and the press's default action was not prevented (a page that cancels `mousedown` drags for itself: jQuery
    // UI) — the nearest draggable element (HTML §6.11.7, reflect.rs `draggable`) of those the press was in as it was
    // made (`press_path`), asked now: a listener of the press may have made one draggable (SortableJS sets the
    // attribute at `pointerdown`) or moved what was pressed out of it, and the drag is of what was under the pointer
    // (html/editing/dnd/platform/mousedown-move-inner-when-dragging-1.html) — once the pointer is `DRAG_THRESHOLD` from
    // where it was pressed. None for a press in a drop-down in it, nor for one a control or an editor keeps
    // (`press_holds`: on the border of a text control or a list box here, on the text of a textarea or an editable
    // element as the drag would begin). Any other press drags, as real input does (2026-12-09, a press at the middle of
    // each and a move of 12 pixels): a text field in a draggable element, a disabled one, an editable element in one
    // off its text, a draggable text field and a range control in Chrome and Firefox both; a textarea or a checkbox in
    // one, and a draggable editing host, off their text, in Chrome alone — Firefox clicks — and Chrome's is taken. Of
    // html/editing/dnd/interactiveelements, five subtests hold the opposite of both browsers — a press on a text
    // field's text (four), on the border of an editable element in a draggable one — and four time out in both, a
    // disabled text field getting no `mouseup` to end them. As the driver says where it says (`NO_DRAG`; `FORCE_DRAG`:
    // what was pressed itself, where nothing of it is draggable).
    fn drag_source(&self, arena: &RealmArena) -> Option<NodeId> {
        if !self.may_drag() {
            return None;
        }
        let forced = self.drag_mode == FORCE_DRAG;
        if self.press_kept.is_some() {
            return None;
        }
        let at = self.press_path.iter().position(|&n| arena.is_connected(n) && crate::reflect::draggable(arena, n));
        let in_drop_down = |at: usize| self.press_path[..=at].iter().any(|&n| arena.is_drop_down(n));
        let dragged = at.filter(|&at| forced || !in_drop_down(at)).map(|at| self.press_path[at]);
        let source = dragged.or(self.pressed.filter(|&p| forced && arena.is_connected(p)))?;
        (forced || !self.held_prevented).then_some(source)
    }

    // An iteration of the model, the pointer over what it is at: `drag` at the source node — the rest planned as that
    // is answered (`drag_outcome`), for its cancellation ends the drag — or, of a drag with no source node, the rest at
    // once.
    fn plan_iteration(&mut self) {
        match self.drag.as_ref().and_then(|d| d.source) {
            Some(source) => self.steps.push_back(Step::Drag("drag", source, None)),
            None => self.plan_over(),
        }
    }
    // …the immediate user selection the element the pointer is at: where that is not the current target element,
    // `dragenter` at it — its related target the element before, as Chrome and Firefox both have it and
    // html/editing/dnd/events/dragenter-dragleave-related-target.html asserts (HTML names a related target for
    // `dragleave` alone, and gives an event none was named for null) — the rest planned as it is answered; else
    // `dragover` at the current target element.
    fn plan_over(&mut self) {
        let Some(drag) = &self.drag else { return };
        match self.at {
            Some(at) if drag.current != Some(at) => self.steps.push_back(Step::Drag("dragenter", at, drag.current)),
            _ => {
                if let Some(current) = drag.current {
                    self.steps.push_back(Step::Drag("dragover", current, None));
                }
            }
        }
    }
    // The drag's end, the user having let go (`dropped`) or its `drag` canceled: `drop` at the current target element
    // where there is a drag operation, `dragleave` there where there is none; `dragend` at the source node; the store
    // gone; and the pointer, whose events the drag held back, over the element it was let go at once more — no button
    // of it held, no release of it for the page (Pointer Events: the pointer was canceled). A drag from outside the page
    // leaves the pointer where it was: it was never the page's.
    fn plan_drag_end(&mut self, dropped: bool) {
        let Some(drag) = &self.drag else { return };
        let (source, current) = (drag.source, drag.current);
        if let Some(current) = current {
            self.steps.push_back(Step::Drag(if dropped && drag.operation { "drop" } else { "dragleave" }, current, None));
        }
        if let Some(source) = source {
            self.steps.push_back(Step::Drag("dragend", source, None));
            self.phases |= MOVE;
        }
        // (…and the select told of what the press that began it picked: Chrome, Firefox)
        if self.picking.is_some() {
            self.release_canceled = false;
            self.steps.push_back(Step::NotifyPicked(None));
        }
        self.steps.push_back(Step::DragEnd);
    }
    // The end of a drag planned already (`plan_drag_end`), which the document it was let go over is gone before: what is left of
    // it is the source's document's.
    fn end_drag_elsewhere(&mut self) {
        let Some(realm) = self.drag.as_ref().map(|d| d.realm) else { return };
        if self.steps.iter().any(|step| matches!(step, Step::DragEnd)) {
            self.steps.retain(|step| matches!(step, Step::Drag("dragend", ..) | Step::DragEnd));
            self.phases = 0;
            self.cid = realm;
        }
    }
    // The drag given up, the command making it having failed — as the user cancels one (HTML, "the drag-and-drop
    // operation was canceled"), from where its end has come: nothing more after its `dragend`, only that after a `drop`,
    // else `dragleave` at the current target element and `dragend` at the source node. It is off the pointer before any
    // of them is dispatched (`ending`): a listener that never returns leaves no drag to the next gesture, and no end
    // fired twice.
    fn plan_abandon(&mut self) {
        let Some(drag) = self.drag.take() else { return };
        let fired = drag.fired;
        if fired != Some("dragend") {
            if let Some(current) = drag.current.filter(|_| fired != Some("drop")) {
                self.steps.push_back(Step::Drag("dragleave", current, None));
            }
            if let Some(source) = drag.source {
                self.steps.push_back(Step::Drag("dragend", source, None));
            }
        }
        self.steps.push_back(Step::DragEnd);
        self.ending = Some(drag);
    }
    // What the DND event last fired leaves to do, `canceled` or not: after `dragstart`, no drag where it was canceled —
    // the pointer is the page's still (Chrome, Firefox) — else the pointer canceled and the first iteration, where the
    // pointer is; after `drag`, the drag's end with no drag operation where it was canceled ("If this event is
    // canceled, the user agent must set the current drag operation to "none"", and the drag ends: HTML — Chrome goes
    // on to drop), else the rest of the iteration; after `dragenter`, its target the current target element, `dragleave`
    // at the one before with the new one its related target, and `dragover`.
    fn drag_outcome(&mut self, arena: &RealmArena, ty: &'static str, target: NodeId, canceled: bool) {
        match ty {
            "dragstart" if canceled => self.steps.push_back(Step::DragEnd),
            "dragstart" => {
                self.plan_cancel(arena);
                if !std::mem::take(&mut self.begin_only) {
                    self.plan_iteration();
                }
            }
            "drag" if canceled => self.plan_drag_end(false),
            "drag" => self.plan_over(),
            // (…the element entered the current target element, its `dragenter` canceled or not. HTML has one that is not
            // canceled hand the target on: "If the immediate user selection is a text control … or an editing host or
            // editable element, and the drag data store item list has an item with the drag data item type string
            // "text/plain" … Set the current target element to the immediate user selection anyway. If the immediate
            // user selection is the body element: Leave the current target element unchanged. Otherwise: Fire a DND event
            // named dragenter at the body element, if there is one, or at the Document object, if not. Then, set the
            // current target element to the body element, regardless of whether that event was canceled or not." That
            // is not followed: Chrome, Firefox and Safari keep the element, and so a page that cancels `dragover` alone
            // has its drop; html/editing/dnd drop/001-006.xhtml, drop/029.html and events/pointer-suppression.html
            // expect it (drop zones with an `ondragover` and no `ondragenter`; a `dragleave` at the image dragged), and
            // so do pages — Discourse's sidebar reorder among them; whatwg/html#11608, open, proposes aligning the
            // text. Re-check when it resolves.)
            "dragenter" => {
                let Some(drag) = &mut self.drag else { return };
                let previous = drag.current.replace(target);
                if let Some(previous) = previous.filter(|&p| p != target) {
                    self.steps.push_back(Step::Drag("dragleave", previous, Some(target)));
                }
                self.steps.push_back(Step::Drag("dragover", target, None));
            }
            _ => {}
        }
    }

    // A press of `button` — the `count`th click of it (a double click's second is 2): the element pressed `:active` from
    // before its `pointerdown`, whichever button (Chrome, Firefox; Selectors 4's current draft names the primary button
    // as an example only) — its `pointerdown` (whose `detail` is 0: Pointer Events) and `mousedown`
    // (its count), the focus, the caret — a second press of the primary button selecting the word — and, of the secondary
    // button, the context menu as on Linux, at the press, whether or not the press was canceled (Chrome,
    // Firefox).
    fn plan_press(&mut self, arena: &RealmArena, hovered: Option<NodeId>) {
        let button = self.button as i32;
        let got = self.process_pending_capture(arena, button);
        let Some(target) = self.target() else { return };
        self.boundaries(arena, hovered, target, got, true);
        self.pressed = Some(target);
        self.pressed_kind = InputKind::of(arena, target).map(|kind| (target, kind));
        self.press_prevented = false;
        self.focus_selected = false;
        self.selecting = None;
        self.in_control = None;
        self.on_selection = None;
        self.on_part = None;
        self.opened_at = None;
        self.spun = None;
        self.sliding = None;
        (self.held_prevented, self.drag_begun, self.taken_by_drag) = (false, false, false);
        self.press_point = self.point;
        self.press_path.clear();
        if self.button == 0 {
            self.press_path.extend(std::iter::successors(Some(target), |&n| crate::geometry::flat_parent(arena, n)).filter(|&n| arena.get(n).is_some_and(NodeData::is_page_element)));
        }
        self.buttons |= button_bit(self.button);
        self.grip = None;
        if self.button == 0 && is_range(arena, target) {
            self.steps.push_back(Step::Grip(target));
        }
        self.steps.push_back(Step::Active(Some(target)));
        if is_text_control(arena, target) || arena.get(target).is_some_and(|n| n.is_html_named("input") && is_temporal(n.input_type())) {
            self.steps.push_back(Step::Control(target, false));
        }
        self.fire("pointerdown", target, None, button, 0, When::Always);
        self.fire("mousedown", target, None, button, self.detail, When::Press);
        if self.button == 0 && is_range(arena, target) {
            self.steps.push_back(Step::Slide(target, true));
        }
        self.steps.push_back(Step::Focus(target));
        self.picking = None;
        if self.button == 0 {
            if self.aimed.is_some() || arena.html_ancestor(target, "option", true).is_some() {
                self.steps.push_back(Step::PressOption(target));
            }
        }
        // (…any button's: Chrome, Firefox)
        self.steps.push_back(Step::Caret(target));
        if self.button == 0 && self.detail == 2 {
            self.steps.push_back(Step::Word(target));
        }
        self.menu_due = self.button == 2;
        self.plan_menu();
    }

    fn plan_menu(&mut self) {
        if let Some(target) = self.target().filter(|_| self.menu_due) {
            self.fire("contextmenu", target, None, self.button as i32, 1, When::Always);
        }
    }

    // A release of `button`: nothing `:active` from before its `pointerup` (Chrome, Firefox), its `pointerup` and `mouseup`
    // at what the pointer is over — a captured pointer's at its capture's target, which loses the capture right after the
    // `pointerup` (§10.5 "implicit release", Firefox), the pointer's boundary events back to what it is at following — then
    // the click: `click` of the primary button, `auxclick` of another (UI Events), at the captured target (Pointer Events
    // §"the click, auxclick and contextmenu events"), else at the nearest flat-tree ancestor the press's target and the
    // release's share (Chrome, Firefox: a press dragged off its element clicks their common ancestor; none where they share
    // none, its press's target gone) — a double click's second followed by its `dblclick` — and the mouse's boundary
    // events back to what the pointer is at (Chrome, Firefox).
    fn plan_release(&mut self, arena: &RealmArena, hovered: Option<NodeId>) {
        // (…a pointer making a drag has no release of its own: the drag ends — and one a drag canceled has none either,
        // however the drag ended)
        if self.drag.is_some() {
            return self.plan_drag_end(true);
        }
        if std::mem::take(&mut self.taken_by_drag) {
            return;
        }
        let button = self.button as i32;
        self.buttons &= !button_bit(self.button);
        self.steps.push_back(Step::Active(None));
        let got = self.process_pending_capture(arena, button);
        let Some(target) = self.target() else { return };
        self.boundaries(arena, hovered, target, got, true);
        let captured = self.capture;
        self.fire("pointerup", target, None, button, 0, When::Always);
        if let Some(c) = captured {
            self.pending_capture = None;
            self.capture = None;
            self.fire("lostpointercapture", c, None, button, 0, When::Connected);
            if let Some(at) = self.at {
                self.boundaries(arena, Some(c), at, None, false);
            }
        }
        self.release_canceled = false;
        self.fire("mouseup", target, None, button, self.detail, When::CompatRelease);
        if self.picking.is_some() {
            self.steps.push_back(Step::NotifyPicked(None));
        }
        if button == 0 && self.aimed.is_none() {
            self.steps.push_back(Step::ReleaseOption(target));
        }
        if let Some(control) = self.spun.take() {
            self.steps.push_back(Step::CommitSpin(control));
        }
        let slid = self.slid();
        if let Some(control) = slid {
            self.steps.push_back(Step::CommitSlide(control));
        }
        // (…before the `click`, whose listener may select: Firefox — Chrome after it)
        if let Some(ControlPress { control, selecting: InControl::Collapse(at, selected), .. }) = self.in_control.take() {
            self.steps.push_back(Step::ControlCaret(control, at, selected));
        }
        if let Some(PressedSelection { at: (node, offset), .. }) = self.on_selection.take() {
            self.steps.push_back(Step::CollapseSelected(node, offset));
        }
        let pressed = self.pressed.take();
        let click = captured.or(slid).or_else(|| pressed.and_then(|p| flat_common_ancestor(arena, p, target)));
        self.clicked = false;
        if let Some(click) = click {
            // (…an `auxclick` at a disabled form control all the same: HTML withholds `click` events alone, and Chrome
            // fires it — Firefox does not — as it does the `contextmenu` of a right press)
            // (…a click on an `<option>` of a select of base appearance picks it, once the click's dispatch is over and not
            // canceled — a list box's is picked at the press — not an activation behavior: an option has none, and a
            // script's `click` picks nothing, as in Chrome and Firefox)
            if button == 0 {
                self.fire("click", click, None, button, self.detail, When::Click);
                if let Some(option) = arena.html_ancestor(click, "option", true) {
                    self.steps.push_back(Step::ClickOption(option));
                }
            } else {
                self.fire("auxclick", click, None, button, self.detail, When::Connected);
            }
            if button == 0 && self.detail == 2 {
                self.fire("dblclick", click, None, button, 2, When::Click);
            }
        }
        if let Some((c, at)) = captured.zip(self.at).filter(|&(c, at)| c != at) {
            let (leave, enter) = crate::event_path::hover_chains(arena, Some(c), Some(at));
            self.boundary_events(Some(c), at, &leave, &enter, ["mouseout", "mouseleave", "mouseover", "mouseenter"], 0, false);
        }
    }

    // The pointer canceled (Pointer Events §"the pointercancel event": the user agent "has determined that a pointer is
    // unlikely to continue to produce events" — a drag of its own beginning): nothing `:active`, `pointercancel` at what
    // the pointer is over — with the button and the pressure of the pointer event before it, as the spec has its
    // properties match and Firefox fires it (Chrome's holds no button) — the capture lost, and the `pointerout` and
    // `pointerleave` the spec has follow it; no mouse event (Chrome, Firefox), and none of the press left: no button
    // held, no click to come — but the `change` of a range it slid (Chrome).
    fn plan_cancel(&mut self, arena: &RealmArena) {
        self.steps.push_back(Step::Active(None));
        if let Some(target) = self.target() {
            self.fire("pointercancel", target, None, -1, 0, When::Always);
            if let Some(c) = self.capture {
                self.fire("lostpointercapture", c, None, -1, 0, When::Connected);
            }
            let (leave, _) = crate::event_path::hover_chains(arena, Some(target), None);
            self.fire("pointerout", target, None, -1, 0, When::Connected);
            for el in leave {
                self.fire("pointerleave", el, None, -1, 0, When::Connected);
            }
        }
        let (picking, sliding) = (self.picking.take(), self.sliding.take());
        self.abandon();
        (self.picking, self.sliding) = (picking, sliding);
        if let Some(control) = self.slid() {
            self.steps.push_back(Step::CommitSlide(control));
        }
        self.canceled = true;
        self.taken_by_drag = true;
    }

    // Nothing `:active` any more, in the document the press was made in, which the pointer may have left.
    fn deactivate(&self, arena: &mut RealmArena) {
        let entered = arena.cur();
        if let Some(pressed_in) = arena.enter_known(self.press_cid) {
            set_active(pressed_in, None);
        }
        arena.enter(entered);
    }

    // …and nothing of a drag left of it either: the next move is a move.
    fn let_go(&mut self) {
        self.abandon();
        (self.drag_begun, self.taken_by_drag, self.begin_only) = (false, false, false);
        self.press_path.clear();
        self.beginning = None;
        self.reading = None;
        self.placing = None;
        self.last_drag = None;
    }
    // The gesture's press let go of with no release: no button held, no flag, no capture.
    fn abandon(&mut self) {
        self.buttons = 0;
        self.pressed = None;
        self.picking = None;
        self.selecting = None;
        self.in_control = None;
        self.on_selection = None;
        self.sliding = None;
        self.prevented = false;
        self.pending_capture = None;
        self.capture = None;
    }

    // The next phase planned, where the steps planned are all taken.
    fn plan(&mut self, arena: &RealmArena) {
        let hovered = arena.hover.filter(|&h| arena.is_connected(h));
        for phase in [LEAVE, MOVE, PRESS, MENU, RELEASE, CANCEL] {
            if self.phases & phase != 0 {
                self.phases &= !phase;
                match phase {
                    LEAVE => self.plan_leave(arena, hovered),
                    MOVE => self.plan_move(arena, hovered),
                    PRESS => self.plan_press(arena, hovered),
                    MENU => self.plan_menu(),
                    RELEASE => self.plan_release(arena, hovered),
                    _ => self.plan_cancel(arena),
                }
                return;
            }
        }
    }

    // The outcome of the event last handed out — whether it was canceled — taken: a `pointerdown`'s sets the flag and,
    // with a `mousedown`'s, prevents the press's default action; a `pointerup` takes the flag, which held its `mouseup`
    // back or not.
    fn take_outcome(&mut self, canceled: bool) {
        match self.last.take() {
            Some("pointerdown") => {
                self.prevented = canceled;
                self.press_prevented |= canceled;
                self.held_prevented |= canceled;
            }
            Some("mousedown") => {
                self.press_prevented |= canceled;
                self.held_prevented |= canceled;
            }
            Some("pointerup") => self.release_prevented = std::mem::take(&mut self.prevented),
            Some("mousemove") => self.move_canceled = canceled,
            Some("mouseup") => self.release_canceled = canceled,
            Some("click") => self.clicked = !canceled,
            Some("selectstart") if canceled => self.selecting = None,
            Some("focus") => self.focus_selected = canceled,
            _ => {}
        }
    }

    // The next step the bindings take: the steps the engine takes itself (`:hover`, `:active`) taken, and an event no
    // longer fired passed over. None at the gesture's end.
    fn next(&mut self, arena: &mut RealmArena) -> Option<Step> {
        loop {
            if self.steps.is_empty() {
                if self.phases == 0 {
                    return None;
                }
                self.plan(arena);
                continue;
            }
            let step = self.steps.pop_front()?;
            match step {
                Step::Active(None) => self.deactivate(arena),
                Step::Active(target) => set_active(arena, target),
                Step::Hover(to) => {
                    let doc = arena.shadow_including_root(to);
                    set_hovered(arena, doc, Some(to));
                }
                Step::Unhover(from) => {
                    let doc = arena.shadow_including_root(from);
                    set_hovered(arena, doc, None);
                }
                // (…a mouse event at what its pointer event's listener took out of the document is at what the pointer is
                // over since, and the press there with it: Chrome 159, Firefox 162, 2026-12-28)
                Step::Fire(f) if matches!(f.when, When::Press | When::CompatRelease | When::Compat) && !arena.is_connected(f.target) && arena.hover.is_some() => {
                    let over = arena.hover.unwrap_or(f.target);
                    self.steps.push_front(step);
                    self.retarget(f.target, over, f.when == When::Press);
                }
                Step::Fire(f) if !self.fires(arena, &f) => {}
                Step::Caret(_) | Step::Word(_) if self.press_prevented => {}
                Step::Slide(_, true) if self.press_prevented => {}
                Step::Slide(_, false) if self.move_canceled || self.sliding.is_none() => {}
                Step::CommitSlide(_) => {
                    // (…one disabled at the release all the same, where the pointer has moved it: Chrome, Firefox)
                    let Some(Sliding { control, before, .. }) = self.sliding.take().filter(|s| s.moved && is_range(arena, s.control) && arena.is_connected(s.control)) else { continue };
                    if range_value(arena, control) != before {
                        return Some(step);
                    }
                    arena.mark_change(control, false);
                }
                Step::CollapseSelected(node, _) if self.release_canceled || !arena.is_connected(node) => {}
                // (…an element click of an option focuses its select and picks it whatever the page prevents: ChromeDriver
                // and geckodriver)
                Step::Focus(_) | Step::PressOption(_) if self.press_prevented && self.aimed.is_none() => {}
                // (…none to a range its `input` listener moved: Chrome, Firefox)
                Step::Focus(target) if self.sliding.as_ref().is_some_and(|s| s.control == target && s.active) && arena.active != Some(target) => {}
                Step::DragOption(_) if self.move_canceled => {}
                // (…asked of no layout: most releases are in no open picker)
                Step::ReleaseOption(at) if self.release_canceled || self.opened_at == Some(self.point) || arena.picker_option(at).is_none() => {}
                Step::ClickOption(_) if !std::mem::take(&mut self.clicked) => {}
                Step::NotifyPicked(None) => {
                    let Some(picking) = self.picking.take().filter(|p| !self.release_canceled && arena.is_connected(p.select)) else { continue };
                    if arena.picked_options(picking.select) != picking.before {
                        return Some(Step::NotifyPicked(Some(picking.select)));
                    }
                }
                // (…the caret set where the press is in an editing host, none on an atom a caret is placed beside — an
                // image, a `<br>` — whose click selects it, ProseMirror's `selectClickedLeaf` an `<img>` a collapse made
                // first would fight)
                Step::Caret(_) if self.on_part.is_some() => {
                    let Some((control, part)) = self.on_part.take() else { continue };
                    let focused = crate::focus::document_focus(arena, control) == Some(control);
                    match part {
                        ControlPart::Spinner { up } if self.button == 0 => {
                            let editable = arena.get(control).is_some_and(|n| !n.is_read_only());
                            if focused && editable {
                                self.spun = Some(control);
                                return Some(Step::Spin(control, up));
                            }
                        }
                        ControlPart::Field(part) if focused => arena.press_temporal(control, part),
                        _ => {}
                    }
                }
                Step::Caret(_) if self.in_control.is_some() => {
                    if let Some(step) = self.press_in_control(arena) {
                        return Some(step);
                    }
                }
                // (…of a `mouseup` canceled, and none where a listener of the release selected something else: Chrome, Firefox)
                Step::ControlCaret(control, at, pressed) => {
                    let (selected, _) = arena.text_selection(control);
                    if !self.release_canceled && arena.is_connected(control) && (selected.start, selected.end) == pressed {
                        if let Some(step) = self.select_in_control(arena, control, (at, at), at) {
                            return Some(step);
                        }
                    }
                }
                Step::Caret(target) => {
                    if !crate::caret::in_caret_atom(arena, target) {
                        if let Some(host) = arena.editing_host(target) {
                            return Some(Step::Caret(host));
                        }
                        if takes_caret(arena, target) {
                            return Some(step);
                        }
                    }
                    if self.button == 0 && self.detail == 1 && self.held & crate::keys::SHIFT == 0 {
                        return Some(Step::Selected(target));
                    }
                }
                Step::Select(at) if crate::rendered::unselectable(arena, at, &mut Default::default()) => {}
                Step::Word(target) if self.in_control.is_some() || (self.selecting.is_none() && arena.editing_host(target).is_none()) => {}
                // (…a press on a customizable select gives the focus to what its picker does: Chrome)
                Step::Focus(target) if self.button == 0 && self.aimed.is_none() && arena.pressed_select(target, self.point).is_some() => {
                    self.steps.clear();
                    return arena.pressed_select(target, self.point).map(Step::PressPicker);
                }
                Step::Focus(target) => {
                    if is_text_control(arena, target) && !arena.is_actually_disabled(target) {
                        let had_focus = crate::focus::document_focus(arena, target) == Some(target);
                        self.in_control = Some(ControlPress { control: target, had_focus, selecting: InControl::Nothing });
                        arena.focusing_control = Some((target, false));
                    }
                    self.last = Some("focus");
                    return Some(step);
                }
                Step::Collapse(..) | Step::CollapseOutside(..) | Step::PressExtend(..) => {
                    self.last = Some("selectstart");
                    return Some(step);
                }
                Step::Fire(f) => {
                    self.last = Some(f.ty);
                    self.menu_due &= f.ty != "contextmenu";
                    return Some(step);
                }
                // (…a DND event at a node taken out of its document — a source node a page replaces with a placeholder as
                // its drag begins, React's way — is fired nowhere, and the drag goes on as if it had been, not canceled:
                // the next thing the model does is what follows it. But `dragend`, which is the source node's wherever
                // it is. Chrome, and Firefox but for a source `dragstart` itself removes.)
                // (…a `dragenter` that could not fire entered nothing: the current target element stays, and is dragged
                // over)
                Step::Drag("dragenter", target, _) if !arena.is_connected(target) => {
                    if let Some(current) = self.drag.as_ref().and_then(|d| d.current) {
                        self.steps.push_back(Step::Drag("dragover", current, None));
                    }
                }
                // (…and that of a selection whose node the drop took out of the editing host it was in, that host's: Chrome,
                // Firefox)
                Step::Drag("dragend", source, None) if !arena.is_connected(source) && self.drag.as_ref().is_some_and(|d| d.moved.is_some_and(|host| host != source && arena.is_connected(host))) => {
                    return self.drag.as_ref().and_then(|d| d.moved).map(|host| Step::Drag("dragend", host, None));
                }
                Step::Drag(ty, target, _) if ty != "dragend" && !arena.is_connected(target) => self.drag_outcome(arena, ty, target, false),
                // (…a related target is a node of the target's realm — the current target element before, connected or
                // not, as HTML names it — else none; one in a shadow tree is retargeted as the event is dispatched)
                Step::Drag(ty, target, related) => {
                    let realm = |n: NodeId| arena.get(n).map(|d| d.realm);
                    let related = related.filter(|&r| realm(r) == realm(target));
                    return Some(Step::Drag(ty, target, related));
                }
                _ => return Some(step),
            }
        }
    }
    // The mouse events planned at `gone` at `over` in its place — and, `press`, what was pressed and its default actions.
    fn retarget(&mut self, gone: NodeId, over: NodeId, press: bool) {
        for step in &mut self.steps {
            match step {
                Step::Fire(f) if f.target == gone && !f.pointer && f.when != When::Click => f.target = over,
                Step::Focus(el) | Step::Caret(el) | Step::Word(el) | Step::PressOption(el) if press && *el == gone => *el = over,
                _ => {}
            }
        }
        if press {
            self.pressed = Some(over);
        }
    }
    // Whether a listener has made another control of the pressed input, by its `type`, and the press has no click, on what is
    // around it neither: what was pressed is gone (Chrome, Firefox) — but of a field that became another field, or a range no
    // field, where the two part.
    fn remade(&self, arena: &RealmArena) -> bool {
        let Some((pressed, was)) = self.pressed_kind else { return false };
        let is = InputKind::of(arena, pressed);
        is != Some(was) && (was != InputKind::Range || is == Some(InputKind::Field))
    }
    fn fires(&self, arena: &RealmArena, f: &Fire) -> bool {
        match f.when {
            When::Always => true,
            When::Connected => arena.is_connected(f.target),
            When::Compat => !self.prevented,
            When::Press => !self.prevented && !arena.click_withheld(f.target),
            When::CompatRelease => !self.release_prevented && !arena.click_withheld(f.target),
            When::Click => arena.is_connected(f.target) && !arena.click_withheld(f.target) && !self.remade(arena),
        }
    }
}

// The nearest element that is `a` or a flat-tree ancestor of it and is `b` or one of `b`'s too — a select, where its
// picker is — and none where they share none.
fn flat_common_ancestor(arena: &RealmArena, a: NodeId, b: NodeId) -> Option<NodeId> {
    std::iter::successors(Some(a), |&n| crate::geometry::flat_parent(arena, n))
        .find(|&n| arena.get(n).is_some_and(NodeData::is_page_element) && crate::geometry::flat_inclusive_ancestor(arena, n, b))
}

// Whether `el` is a control the user edits text in, where a press places the caret in its value.
pub(crate) fn is_text_control(arena: &RealmArena, el: NodeId) -> bool {
    arena.get(el).is_some_and(|d| d.is_html_named("textarea") || (d.is_html_named("input") && d.input_has(crate::input_types::TYPED)))
}
// Whether a press on `target` places the caret in the text there: not a
// control's or a draggable element's — a link's, an image's — nor text no user selects (rendered.rs `unselectable`), nor
// what holds none. (Chrome and Firefox, measured 2026-12-24: a press there keeps the selection there is.)
fn takes_caret(arena: &RealmArena, target: NodeId) -> bool {
    let holds = |n: NodeId| {
        arena.get(n).is_some_and(|d| d.is_html() && matches!(&*d.local_name, "button" | "input" | "select" | "textarea")) || crate::reflect::draggable(arena, n)
    };
    arena.is_element(target)
        && !crate::caret::in_caret_atom(arena, target)
        && !std::iter::successors(Some(target), |&n| crate::geometry::flat_parent(arena, n)).any(holds)
        && !crate::rendered::unselectable(arena, target, &mut Default::default())
}

// …and whether the place nearest the pointer is one in `el`'s text: a link's too, beside which the page was pressed, or
// over which a selection is dragged — nor a text control's, a button's of a selection dragged over it alone (Chrome,
// Firefox).
fn holds_caret(arena: &RealmArena, el: NodeId, dragged: bool) -> bool {
    let control = |n: NodeId| arena.get(n).is_some_and(|d| d.is_html() && (matches!(&*d.local_name, "input" | "select" | "textarea") || (!dragged && &*d.local_name == "button")));
    !std::iter::successors(Some(el), |&n| crate::geometry::flat_parent(arena, n)).any(control) && !crate::rendered::unselectable(arena, el, &mut Default::default())
}

// The element being activated (`:active`): `target`, or none.
pub(crate) fn set_active(arena: &mut RealmArena, target: Option<NodeId>) {
    if let Some(prev) = arena.active.filter(|&a| Some(a) != target) {
        let bits = arena.get(prev).map_or(0, |n| n.state);
        arena.set_state(prev, bits & !STATE_ACTIVE);
    }
    if let Some(target) = target {
        let bits = arena.get(target).map_or(0, |n| n.state);
        arena.set_state(target, bits | STATE_ACTIVE);
    }
}

// A step as the bindings take it: `[kind, type, target, relatedTarget, button, buttons, detail, pressure, flags]` for an
// event (`kind` FIRE_POINTER or FIRE_MOUSE, `flags` BUBBLES | CANCELABLE), `[kind, element]` for the rest.
const FIRE_POINTER: u32 = 0;
const FIRE_MOUSE: u32 = 1;
const FOCUS: u32 = 3;
// …`[CARET, element, focus]`: the text geometry made current (layout.js `ensureLayout`) — the editing host the element
// is focused first where it is not (`focus`), and any line-wise caret move forgotten — and the step answered;
// `[COLLAPSE, node, offset]`: the selection collapsed there, its `selectstart` fired first, whether that was canceled the
// answer — `COLLAPSE_OUTSIDE` where what is selected does not hold that point; `[EXTEND, node, offset]`: the selection
// extended to there — one there is none of begun there; `PRESS_EXTEND` besides fires the `selectstart` of one that held
// nothing.
const CARET: u32 = 4;
const COLLAPSE: u32 = 10;
const COLLAPSE_OUTSIDE: u32 = 14;
// …`COLLAPSE_SELECTED`, on the contrary, where what is selected is some text that does; and `[SELECTED, element]`: answered with
// what is selected.
const COLLAPSE_SELECTED: u32 = 19;
const SELECTED: u32 = 20;
const EXTEND: u32 = 13;
const PRESS_EXTEND: u32 = 15;
const WORD: u32 = 5;
// …`[CONTROL_SELECTED, control, ranged]`: what the engine selected in a text control's value, for its `selectionchange` —
// and, some text, its `select` — to be fired.
const CONTROL_SELECTED: u32 = 16;
// …`[PICKED, select, changed]`: the options whose selectedness the pointer changed, for the bindings to show
// (form-fields.js `userPicked`); `[NOTIFY_PICKED, select]`: its `input` and `change` to fire.
const PICKED: u32 = 11;
// …`[SPIN, control, key]`: a number field's value stepped by its spinner, as `key` steps it (input_value.rs `ValueKey`).
const SPIN: u32 = 17;
// …`[COMMIT_SPIN, control]`: its change committed.
const COMMIT_SPIN: u32 = 18;
// …`[SLIDE, control, value]`: a range slid to `value`.
const SLIDE: u32 = 22;
// …`[COMMIT_SLIDE, control]`: its change committed.
const COMMIT_SLIDE: u32 = 23;
const NOTIFY_PICKED: u32 = 12;
// …`[READ_TEXT, source]`: the text geometry made current (layout.js `ensureLayout`), and the step answered.
const READ_TEXT: u32 = 9;
// …`[DRAG_BEGIN, source, dragged, selected]`, answered with a new DataTransfer, its drag data store, and the markup and the
// text of what is dragged: the document's selection where it is that (`selected`), the markup alone of the link or the image
// `dragged`; `[FIRE_DRAG, type, target, relatedTarget, buttons, cancelable, dataTransfer, realm]`; `[INSERT_DROPPED, editor,
// node, offset, from, image, dataTransfer, realm]` (`DropPlace`); `[DRAG_END, dataTransfer, realm]` — `realm` that of the
// DataTransfer, the one the drag was begun in.
const INSERT_DROPPED: u32 = 21;
const DRAG_BEGIN: u32 = 6;
const FIRE_DRAG: u32 = 7;
const DRAG_END: u32 = 8;
const BUBBLES: u32 = 1;
const CANCELABLE: u32 = 2;
// (…`number` a CARET's focus — 1 where the host is to be focused — a COLLAPSE's offset, or a CONTROL_SELECTED's
// `select` to fire)
fn step_value<'s>(scope: &mut v8::PinScope<'s, '_>, step: Step, number: u32) -> v8::Local<'s, v8::Value> {
    let (kind, el) = match step {
        Step::Fire(f) => return fire_value(scope, f),
        Step::Focus(el) => (FOCUS, el),
        Step::Caret(el) => (CARET, el),
        Step::Select(el) | Step::Control(el, _) => (CARET, el),
        Step::ControlSelected(control, _) => (CONTROL_SELECTED, control),
        Step::Collapse(node, _) => (COLLAPSE, node),
        Step::CollapseSelected(node, _) => (COLLAPSE_SELECTED, node),
        Step::Selected(el) => (SELECTED, el),
        Step::CollapseOutside(node, _) => (COLLAPSE_OUTSIDE, node),
        Step::Extend(node, _) => (EXTEND, node),
        Step::PressExtend(node, _) => (PRESS_EXTEND, node),
        Step::Word(el) => (WORD, el),
        Step::NotifyPicked(Some(select)) => (NOTIFY_PICKED, select),
        Step::Spin(control, _) => (SPIN, control),
        Step::CommitSpin(control) => (COMMIT_SPIN, control),
        Step::CommitSlide(control) => (COMMIT_SLIDE, control),
        Step::ReadText(el) => (READ_TEXT, el),
        Step::DragBegin(..)
        | Step::Drag(..)
        | Step::Insert(_)
        | Step::DragEnd
        | Step::Active(_)
        | Step::Hover(_)
        | Step::Unhover(_)
        | Step::PressOption(_)
        | Step::DragOption(_)
        | Step::ClickOption(_)
        | Step::PressPicker(_)
        | Step::ReleaseOption(_)
        | Step::ClosePicker(_)
        | Step::ControlCaret(..)
        | Step::Grip(_)
        | Step::Slide(..)
        | Step::NotifyPicked(None) => unreachable!("taken by the engine, or made with its drag"),
    };
    let kind = v8::Integer::new_from_unsigned(scope, kind).into();
    let el = crate::dom::node_value(scope, Some(el));
    if matches!(step, Step::Caret(_) | Step::Select(_) | Step::Control(..) | Step::ControlSelected(..) | Step::Spin(..) | Step::Collapse(..) | Step::CollapseOutside(..) | Step::CollapseSelected(..) | Step::Extend(..) | Step::PressExtend(..)) {
        let number = v8::Integer::new_from_unsigned(scope, number).into();
        return v8::Array::new_with_elements(scope, &[kind, el, number]).into();
    }
    v8::Array::new_with_elements(scope, &[kind, el]).into()
}
fn fire_value<'s>(scope: &mut v8::PinScope<'s, '_>, f: Fire) -> v8::Local<'s, v8::Value> {
    // (…the flags of its type: an enter or a leave neither bubbles nor is cancelable, a raw update and a capture's got or
    // lost is not cancelable — Pointer Events' and UI Events' tables)
    let flags = match f.ty {
        "pointerenter" | "pointerleave" | "mouseenter" | "mouseleave" => 0,
        "gotpointercapture" | "lostpointercapture" | "pointercancel" | "pointerrawupdate" => BUBBLES,
        _ => BUBBLES | CANCELABLE,
    };
    // (…a pointer's pressure 0.5 while a button is held, 0 while none is: a pointer that reports none, Pointer Events)
    let pressure = if f.buttons != 0 { 0.5 } else { 0.0 };
    let kind = v8::Integer::new_from_unsigned(scope, if f.pointer { FIRE_POINTER } else { FIRE_MOUSE }).into();
    let ty = v8::String::new_from_one_byte(scope, f.ty.as_bytes(), v8::NewStringType::Internalized).unwrap().into();
    let target = crate::dom::node_value(scope, Some(f.target));
    let related = crate::dom::node_value(scope, f.related);
    let numbers: [v8::Local<v8::Value>; 5] = [f.button as f64, f.buttons as f64, f.detail as f64, pressure, flags as f64].map(|n| v8::Number::new(scope, n).into());
    let mut all: Vec<v8::Local<v8::Value>> = vec![kind, ty, target, related];
    all.extend(numbers);
    // (…a move's alone: "zero for all mouse events except `mousemove` and `pointermove`" — and a raw update's, as Chrome
    // and Firefox)
    if matches!(f.ty, "pointerrawupdate" | "pointermove" | "mousemove") {
        all.extend(crate::dom::dom(scope).mouse.movement.map(|n| -> v8::Local<v8::Value> { v8::Number::new(scope, n).into() }));
    }
    v8::Array::new_with_elements(scope, &all).into()
}

// A drag's step as the bindings take it, what "fire a DND event" has of the store done as its event is handed out: its
// mode and the DataTransfer's dropEffect for the event; the store let go of at the drag's end, the drag over.
fn drag_step_value<'s>(scope: &mut v8::PinScope<'s, '_>, step: Step) -> v8::Local<'s, v8::Value> {
    let (transfer, store, realm, from_outside) = {
        let mouse = &mut crate::dom::dom(scope).mouse;
        let drag = mouse.ending.as_mut().or(mouse.drag.as_mut()).expect("a drag's step is planned of a drag");
        if let Step::Drag(ty, ..) = step {
            drag.fired = Some(ty);
        }
        (drag.transfer.clone(), drag.store.clone(), drag.realm, drag.source.is_none())
    };
    let (transfer, store) = (v8::Local::new(scope, transfer), v8::Local::new(scope, store));
    let realm: v8::Local<v8::Value> = v8::Integer::new(scope, realm).into();
    let items: Vec<v8::Local<v8::Value>> = match step {
        Step::Drag(ty, target, related) => {
            // (…an element of another document being none of this one's: Chrome, Firefox)
            let arena = &crate::dom::dom(scope).arena;
            let related = related.filter(|&n| arena.get(n).map(|n| n.realm) == arena.get(target).map(|n| n.realm));
            crate::drag_data_store::event_firing(scope, store, ty, from_outside);
            crate::dom::dom(scope).mouse.last_drag = Some((ty, target));
            vec![
                v8::Integer::new_from_unsigned(scope, FIRE_DRAG).into(),
                v8::String::new_from_one_byte(scope, ty.as_bytes(), v8::NewStringType::Internalized).unwrap().into(),
                crate::dom::node_value(scope, Some(target)),
                crate::dom::node_value(scope, related),
                // (…the button that began the drag still held at `dragstart`, none from then on: Chrome, Firefox)
                v8::Integer::new_from_unsigned(scope, u32::from(ty == "dragstart")).into(),
                // (…"If e is not dragleave or dragend, then initialize event's cancelable attribute to true")
                v8::Boolean::new(scope, !matches!(ty, "dragleave" | "dragend")).into(),
                transfer,
                realm,
            ]
        }
        Step::Insert(DropPlace { editor, node, offset, from, image }) => vec![
            v8::Integer::new_from_unsigned(scope, INSERT_DROPPED).into(),
            crate::dom::node_value(scope, Some(editor)),
            crate::dom::node_value(scope, Some(node)),
            v8::Integer::new_from_unsigned(scope, offset).into(),
            crate::dom::node_value(scope, from),
            crate::dom::node_value(scope, image),
            transfer,
            realm,
        ],
        _ => {
            crate::drag_data_store::end_drag(scope, store);
            let mouse = &mut crate::dom::dom(scope).mouse;
            if mouse.ending.take().is_none() {
                mouse.drag = None;
            }
            vec![v8::Integer::new_from_unsigned(scope, DRAG_END).into(), transfer, realm]
        }
    };
    v8::Array::new_with_elements(scope, &items).into()
}

// The kinds of input that show something of their own to press.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum InputKind {
    Field,
    Temporal,
    Range,
    File,
}
impl InputKind {
    fn of(arena: &RealmArena, id: NodeId) -> Option<InputKind> {
        let input = arena.get(id).filter(|n| n.is_html_named("input"))?;
        match input.input_type() {
            "range" => Some(InputKind::Range),
            "file" => Some(InputKind::File),
            ty if is_temporal(ty) => Some(InputKind::Temporal),
            _ => input.input_has(crate::input_types::TYPED).then_some(InputKind::Field),
        }
    }
}
// A range held by its thumb: the value it had as it was pressed, and whether the pointer has given it another since.
struct Sliding {
    control: NodeId,
    before: String,
    moved: bool,
    // Whether it was `:active` as it was pressed, which one that is moved in the document is no more.
    active: bool,
}
// Whether `id` is a range (an `<input type=range>`), and whether a user may slide it: one in a document, with a box as that was
// laid out last, not disabled.
fn is_range(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.is_html_named("input") && n.input_type() == "range")
}
fn slides(arena: &RealmArena, id: NodeId) -> bool {
    is_range(arena, id) && arena.is_connected(id) && !arena.is_actually_disabled(id) && crate::geometry::laid_out_box(arena, id).is_some()
}
fn range_value(arena: &RealmArena, id: NodeId) -> String {
    arena.get(id).map_or_else(String::new, |n| arena.sanitized_value(n, "range"))
}
// The thumb of the range `control` measured as it is pressed (`Step::Grip`).
fn grip_step(scope: &mut v8::PinScope<'_, '_>, control: NodeId) {
    let cid = crate::dom::dom(scope).mouse.cid;
    if crate::walk_ops::lay_out_around(scope, cid, control).is_ok() {
        let d = crate::dom::dom(scope);
        d.mouse.grip = d.arena.enter_known(cid).and_then(|arena| thumb_of(arena, d.styles.get(&cid), control));
    }
}
// The value the pointer slides the range `control` to (`Step::Slide`), the page laid out as it stands: none where it is what
// it has. A press takes hold of its thumb; one a listener disabled, or made another control of, is let go of (Chrome).
fn slide_step(scope: &mut v8::PinScope<'_, '_>, control: NodeId, press: bool) -> Option<String> {
    let cid = crate::dom::dom(scope).mouse.cid;
    crate::walk_ops::lay_out_around(scope, cid, control).ok()?;
    let d = crate::dom::dom(scope);
    let arena = d.arena.enter_known(cid)?;
    if !slides(arena, control) {
        d.mouse.sliding = None;
        return None;
    }
    let (now, active) = (range_value(arena, control), arena.active == Some(control));
    let thumb = d.mouse.grip.filter(|_| press).or_else(|| thumb_of(arena, d.styles.get(&cid), control))?;
    let to = slid_to(arena, control, [d.mouse.point.0, d.mouse.point.1], thumb, press).filter(|to| *to != now);
    if press {
        d.mouse.sliding = Some(Sliding { control, before: now, moved: false, active });
    }
    if let Some(sliding) = d.mouse.sliding.as_mut() {
        sliding.moved |= to.is_some();
    }
    to
}

// What the pointer does to a select's options (`Step::PressOption`, `DragOption`, `ClickOption`, `ReleaseOption`), the page
// styled as it stands for which of them are shown: the select and the options whose selectedness that changed, none where
// it did nothing. An element click of an option toggles it in a `multiple` select and picks it in another, its events fired at
// once: its press is the driver's (ChromeDriver, geckodriver).
fn option_step(scope: &mut v8::PinScope<'_, '_>, step: Step) -> Option<(NodeId, Vec<NodeId>)> {
    let cid = crate::dom::dom(scope).mouse.cid;
    crate::walk_ops::lay_out_realm(scope, cid).ok()?;
    let d = crate::dom::dom(scope);
    let arena = d.arena.enter_known(cid)?;
    let mouse = &mut d.mouse;
    let (select, changed) = match step {
        Step::PressOption(target) => match mouse.aimed {
            Some(option) => {
                let select = arena.aimed_select(option)?;
                let changed = arena.picked_by_user(|arena| arena.click_option(select, option));
                if !changed.is_empty() {
                    mouse.steps.push_front(Step::NotifyPicked(Some(select)));
                }
                (select, changed)
            }
            None => {
                let (select, option) = arena.pressed_option(target)?;
                mouse.picking = Some(Picking { select, before: arena.picked_options(select) });
                let press = arena.press_with(select, mouse.held);
                (select, arena.picked_by_user(|arena| arena.press_option(select, option, press)))
            }
        },
        Step::DragOption(at) => {
            let option = arena.html_ancestor(at, "option", true)?;
            let select = arena.option_select(option).filter(|&s| mouse.picking.as_ref().is_some_and(|p| p.select == s))?;
            (select, arena.picked_by_user(|arena| arena.drag_to_option(select, option)))
        }
        Step::ClickOption(option) => {
            let select = arena.base_select_of(option)?;
            let changed = arena.picked_by_user(|arena| arena.click_option(select, option));
            if !changed.is_empty() {
                mouse.steps.push_front(Step::NotifyPicked(Some(select)));
            }
            (select, changed)
        }
        Step::ReleaseOption(target) => {
            let (select, option) = arena.picker_option(target)?;
            let changed = arena.picked_by_user(|arena| arena.click_option(select, option));
            mouse.steps.push_front(Step::ClosePicker(select));
            if !changed.is_empty() {
                mouse.steps.push_front(Step::NotifyPicked(Some(select)));
            }
            (select, changed)
        }
        _ => unreachable!("no step of a select's options"),
    };
    (!changed.is_empty()).then_some((select, changed))
}

// The gesture's next step to the bindings, or — at its end — what it answers (PRESS_PREVENTED | DRAGGING).
fn answer_next(scope: &mut v8::PinScope<'_, '_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let d = crate::dom::dom(scope);
    let there = |d: &mut crate::dom::Dom, cid: i32| d.arena.enter_known(cid).is_some_and(|arena| arena.navigables.fully_active(cid));
    // (…none past its document's end, a frame whose listener removed it — but a drag's, of another document, which ends there:
    // `dragend` at its source, Chrome 159, 2026-12-29)
    if !there(d, d.mouse.cid) {
        d.mouse.end_drag_elsewhere();
    }
    let cid = d.mouse.cid;
    let next = if there(d, cid) { d.arena.enter_known(cid).and_then(|arena| d.mouse.next(arena)) } else { None };
    match next {
        Some(step @ (Step::PressPicker(select) | Step::ClosePicker(select))) => {
            let done = if matches!(step, Step::PressPicker(_)) {
                crate::pickers::press(scope, select).map(|opened| {
                    let mouse = &mut crate::dom::dom(scope).mouse;
                    mouse.opened_at = opened.then_some(mouse.point);
                })
            } else {
                crate::pickers::close_picker(scope, select)
            };
            if done.is_some() {
                answer_next(scope, rv);
            }
        }
        Some(step @ (Step::PressOption(_) | Step::DragOption(_) | Step::ClickOption(_) | Step::ReleaseOption(_))) => {
            let Some((select, changed)) = option_step(scope, step) else { return answer_next(scope, rv) };
            let kind = v8::Integer::new_from_unsigned(scope, PICKED).into();
            let select = crate::dom::node_value(scope, Some(select));
            let changed = crate::dom::nodes_value(scope, cid, &changed);
            rv.set(v8::Array::new_with_elements(scope, &[kind, select, changed]).into());
        }
        Some(Step::Grip(control)) => {
            grip_step(scope, control);
            answer_next(scope, rv);
        }
        Some(Step::Slide(control, press)) => {
            let Some(value) = slide_step(scope, control, press) else { return answer_next(scope, rv) };
            let kind = v8::Integer::new_from_unsigned(scope, SLIDE).into();
            let control = crate::dom::node_value(scope, Some(control));
            let value = v8::String::new(scope, &value).unwrap().into();
            rv.set(v8::Array::new_with_elements(scope, &[kind, control, value]).into());
        }
        Some(step @ Step::NotifyPicked(Some(select))) => {
            if let Some(arena) = d.arena.enter_known(cid) {
                arena.note_user_picked(select);
            }
            let value = step_value(scope, step, 0);
            rv.set(value);
        }
        Some(step @ (Step::Drag(..) | Step::Insert(_) | Step::DragEnd)) => {
            let value = drag_step_value(scope, step);
            rv.set(value);
        }
        Some(Step::DragBegin(source, selected)) => {
            d.mouse.beginning = Some((source, selected));
            let kind = v8::Integer::new_from_unsigned(scope, DRAG_BEGIN).into();
            let of = if selected { None } else { crate::drag_and_drop::dragged_element(&crate::dom::dom(scope).arena, source) };
            let items = [kind, crate::dom::node_value(scope, Some(source)), crate::dom::node_value(scope, of), v8::Boolean::new(scope, selected).into()];
            rv.set(v8::Array::new_with_elements(scope, &items).into());
        }
        Some(step) => {
            let number = match step {
                Step::ReadText(source) => {
                    d.mouse.reading = Some(source);
                    0
                }
                Step::Caret(el) => {
                    let host = d.arena.editing_host(el);
                    d.mouse.placing = Some(Placing::Press(host));
                    u32::from(host.is_some() && crate::focus::document_focus(&d.arena, el) != Some(el))
                }
                Step::Select(_) => {
                    d.mouse.placing = Some(Placing::Drag);
                    0
                }
                Step::Selected(_) => {
                    d.mouse.placing = Some(Placing::Selected);
                    0
                }
                Step::Control(control, drag) => {
                    d.mouse.placing = Some(if drag { Placing::DragControl(control) } else { Placing::PressControl(control) });
                    0
                }
                Step::ControlSelected(_, ranged) => u32::from(ranged),
                Step::Spin(_, up) => (if up { ValueKey::Up } else { ValueKey::Down }) as u32,
                Step::Collapse(_, offset) | Step::CollapseOutside(_, offset) | Step::CollapseSelected(_, offset) | Step::Extend(_, offset) | Step::PressExtend(_, offset) => offset,
                _ => 0,
            };
            let value = step_value(scope, step, number);
            rv.set(value);
        }
        None => {
            let mouse = &crate::dom::dom(scope).mouse;
            let answer = if mouse.press_prevented { PRESS_PREVENTED } else { 0 } | if mouse.drag.is_some() { DRAGGING } else { 0 };
            rv.set_uint32(answer);
        }
    }
}

// __dom.pointerGesture(phases, nid, button, count, x, y, held, aimed) -> the first step of a gesture of the mouse pointer
// at the element `nid` — where it is from now on, the viewport point (`x`, `y`) — of `phases` (MOVE | PRESS | RELEASE |
// CANCEL; of a press NO_DRAG or FORCE_DRAG, of a move BEGIN_ONLY; ABANDON alone), its `button` pressed or released the
// `count`th time, the modifier keys `held` (keys.rs's bits), a press that of an element click of the option `aimed` where
// that is one; its answer where it has none.
fn gesture_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    let phases = args.get(0).uint32_value(scope).unwrap_or(0);
    let at = crate::dom::nid_arg(scope, &args, 1);
    let button = args.get(2).uint32_value(scope).unwrap_or(0);
    let detail = args.get(3).uint32_value(scope).unwrap_or(1);
    let point = (args.get(4).number_value(scope).unwrap_or(0.0), args.get(5).number_value(scope).unwrap_or(0.0));
    let held = args.get(6).uint32_value(scope).unwrap_or(0);
    let aimed = crate::dom::nid_arg(scope, &args, 7);
    let cid = crate::dom::realm_id(scope);
    end_stale_drag(scope);
    let d = crate::dom::dom(scope);
    if phases & PRESS != 0 {
        // (…none of a press the driver has dragged whatever it is on: `FORCE_DRAG`)
        let held = match (at, d.arena.enter_known(cid)) {
            (Some(target), Some(arena)) if button == 0 && phases & FORCE_DRAG == 0 => press_holds(arena, target, point),
            _ => (None, None),
        };
        (d.mouse.press_kept, d.mouse.press_editor) = held;
    }
    let mouse = &mut d.mouse;
    mouse.steps.clear();
    mouse.last = None;
    mouse.press_prevented = false;
    mouse.point = point;
    // (…a press no release followed — a gesture the driver abandoned, a delayed click a navigation overtook — is over
    // before another begins, and with it a drag it was making: the driver presses one button at a time)
    if phases & PRESS != 0 {
        let dropped = mouse.drag.take();
        if mouse.buttons != 0 {
            mouse.abandon();
            mouse.deactivate(&mut d.arena);
        }
        d.mouse.press_cid = cid;
        d.mouse.drag_mode = phases & (NO_DRAG | FORCE_DRAG);
        d.mouse.aimed = aimed.filter(|&o| d.arena.enter_known(cid).is_some_and(|arena| arena.pickable_select(o).is_some() && arena.picker_option(o).is_none()));
        if let Some(drag) = dropped {
            let store = v8::Local::new(scope, drag.store);
            crate::drag_data_store::end_drag(scope, store);
        }
    }
    let mouse = &mut crate::dom::dom(scope).mouse;
    mouse.at = at.or(mouse.at);
    mouse.held = held;
    mouse.begin_only = phases & BEGIN_ONLY != 0;
    mouse.into_frame = phases & INTO_FRAME != 0;
    mouse.still = phases & STILL != 0;
    (mouse.phases, mouse.button, mouse.detail, mouse.cid) = (phases & (LEAVE | MOVE | PRESS | MENU | RELEASE | CANCEL), button, detail, cid);
    if phases & ABANDON != 0 {
        mouse.plan_abandon();
        // (…no move brings back a pointer nothing aims)
        mouse.phases = 0;
        mouse.let_go();
        let d = crate::dom::dom(scope);
        d.mouse.deactivate(&mut d.arena);
    }
    if phases & LEAVE != 0 {
        let arena = crate::dom::realm(scope, cid);
        arena.pointed = None;
        arena.note_observers();
    }
    // (…the frame's container is what is under the pointer in each document around it)
    if phases & INTO_FRAME != 0 {
        finds(scope, cid, at);
    }
    if phases & (MOVE | PRESS | RELEASE) != 0 && phases & (INTO_FRAME | STILL) == 0 {
        let place = in_page(scope, cid, point.into());
        let mouse = &mut crate::dom::dom(scope).mouse;
        mouse.place = place.or(Some((cid, point.into())));
        if phases & MOVE != 0 {
            mouse.note_movement();
        }
    }
    answer_next(scope, rv);
}

// __dom.pointerFinds(nid) -> whether what is under the pointer in the calling realm's document as it comes there, `nid`, is
// another element than was there last: what the driver aims it at may be neither (layout.js `pointerTargetOf`).
fn finds_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let found = crate::dom::nid_arg(scope, &args, 0);
    let cid = crate::dom::realm_id(scope);
    rv.set_bool(finds(scope, cid, found));
}
fn finds(scope: &mut v8::PinScope<'_, '_>, cid: i32, found: Option<NodeId>) -> bool {
    let places = places(scope, cid);
    let st = &mut **crate::dom::realm(scope, cid);
    st.pointed_at = places;
    let other = std::mem::replace(&mut st.pointed, found) != found || st.hover_lost;
    st.note_observers();
    other
}
// Where realm `cid`'s boxes are, its document styled as it stands, by the changes that may have moved one (dom.rs `note_felt`),
// the changes of its rules — a `@counter-style` or a font face moves boxes with no restyle — and the scrolls: what is under a
// pointer that stays moves with it alone — whatever moved them, a state, an animation of what a layout reads, and the `:hover`
// of the pointer's own coming there, one that moves the element from under it having it come and go for as long as something
// asks for frames (Chrome 159, Firefox 162) — but not with an animation that moves no box, with a write of an attribute that
// moves none by its rules (attributes.rs `felt_by_rules_alone`), nor with a node that lays nothing out (mutation.rs
// `lays_out`). Any other mutation counts as having moved them, one that moved none too: Firefox 162 looks for a text and an
// element wherever they are, Chrome 159 as its layout ran.
fn places(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<u32> {
    crate::sheet_feed::styled(scope, cid).ok()?;
    let realm = crate::dom::realm(scope, cid);
    let generation = |which| realm.generations.get(which);
    Some(realm.felt.get().wrapping_add(generation(crate::dom::GEN_CASCADE)).wrapping_add(generation(crate::dom::GEN_SCROLL)))
}
// Whether the pointer is in realm `realm`'s document: it came there, or that is the document its frame, which the pointer is
// on, has shown since, parsed — both engines tell it of the pointer, where they tell a page's next one nothing before a move
// (Chrome 159, Firefox 162's synthesized moves, 2026-12-29).
pub(crate) fn under_pointer(arena: &RealmArena, realm: i32) -> bool {
    let pointed = |realm| arena.realm_state(realm).and_then(|st| st.pointed);
    pointed(realm).is_some() || {
        let container = arena.live_container(realm);
        container.and_then(|c| arena.get(c)).is_some_and(|c| pointed(c.realm) == container)
            && arena.realm_document(realm).is_some_and(|doc| arena.document_states.lifecycle(doc).ready != crate::document_lifecycle::READY_LOADING)
    }
}
// A rendering update asked for, by something of realm `realm`'s document, that looks at what is under the pointer in each document of
// its window the pointer is in: a frame that loads or takes the focus has the page round it looked at (Chrome 159, Firefox 162).
pub(crate) fn owe_look(scope: &mut v8::PinScope<'_, '_>, realm: i32) {
    let arena = &crate::dom::dom(scope).arena;
    let window = arena.top_level_realm(realm);
    for realm in arena.event_loop_realms() {
        let arena = &mut crate::dom::dom(scope).arena;
        if arena.top_level_realm(realm) != window || !under_pointer(arena, realm) {
            continue;
        }
        let Some(st) = arena.realm_state_mut(realm) else { continue };
        st.look_asked = true;
        st.note_observers();
        crate::observations::owe(scope, realm, crate::observations::POINTED);
    }
}
// …and none asked for any more, one having looked.
pub(crate) fn looked(st: &mut crate::dom::RealmState) {
    if std::mem::take(&mut st.look_asked) {
        st.note_observers();
    }
    crate::observations::ran(st, crate::observations::POINTED);
}
// __dom.pointerStill() -> where the pointer stays while what is under it in the calling realm's document may be another
// (`places`), `[realm, x, y, held]`, a point of the viewport of realm `realm`'s, the outermost document around, and the
// modifier keys held there (keys.rs's bits; Firefox 162, as UI Events has them, Chrome 159 none): Pointer Events has its
// boundary events of a layout change too, which it lets a browser put off "because of performance reasons". It is asked as a
// rendering update begins that something asked for, as in Chrome 159: what took what was there out of the document asks for
// one, and so do a move of the focus, a fragment navigation, the load of a frame's document and the start of a transform's
// animation (`owe_look`), but no other change does, nor one an update made itself (`render_ends`) — a page rendered in an
// animation frame callback is found under the pointer at the frame something else asks for, and on a page at rest never.
// (Firefox 162 looks within that frame, or some 100 ms after a scroll or a change of style.) Undefined for a pointer that a
// drag or a capture has.
fn still_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let d = crate::dom::dom(scope);
    let place = d.mouse.place.filter(|_| crosses(&d.mouse));
    let held = if d.mouse.buttons == 0 { 0 } else { d.mouse.held };
    let top = d.arena.top_level_realm(cid);
    let st = &mut **crate::dom::realm(scope, cid);
    looked(st);
    let Some((page, at)) = place else { return };
    // (…gone to another window since: asked of no more)
    if top != page {
        st.pointed = None;
        st.note_observers();
        return;
    }
    let places = places(scope, cid);
    let st = &mut **crate::dom::realm(scope, cid);
    if std::mem::replace(&mut st.pointed_at, places) == places && !st.hover_lost {
        return;
    }
    let items = [f64::from(page), at[0], at[1], f64::from(held)].map(|v| v8::Number::new(scope, v).into());
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// The frames the pointer crosses as it comes to an element, whose documents it is told in one at a time, each by a gesture of
// its own in its realm (bridge.entry.js `crossFrames`): none of a pointer that is making a drag, whose own events tell of it,
// nor of one captured, or that slides a range, whose events are its capture's or the range's.
fn crosses(mouse: &MousePointer) -> bool {
    mouse.drag.is_none() && goes_into_frames(mouse)
}
pub(crate) fn goes_into_frames(mouse: &MousePointer) -> bool {
    mouse.capture.is_none() && mouse.pending_capture.is_none() && mouse.sliding.is_none()
}
// The realm whose document has the pointer, wherever it is: that of the element that captured it, or of the range it
// slides, or, of a press made in a frame's document, that frame's until the release (Chrome 159 and Firefox 162, whatever
// was pressed, and canceled or not) — but a drag's, which goes where it is. None while no document has.
fn holder(arena: &RealmArena, mouse: &mut MousePointer) -> Option<i32> {
    if mouse.drag.is_some() {
        return None;
    }
    mouse.lose_capture_of_gone(arena);
    let captured = mouse.pending_capture.or_else(|| mouse.slid()).and_then(|c| arena.get(c)).map(|n| n.realm);
    captured.or_else(|| Some(mouse.press_cid).filter(|&cid| mouse.buttons != 0 && arena.live_container(cid).is_some()))
}
// __dom.pointerHeld(x, y) -> `[realm, x, y]`: the realm that has the pointer (`holder`), another than the calling one, and
// where the point (`x`, `y`) of the calling one's viewport is in its own; undefined for none.
fn held_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let d = crate::dom::dom(scope);
    let Some(holder) = holder(&d.arena, &mut d.mouse).filter(|&holder| holder != cid) else { return };
    let at = [0, 1].map(|i| args.get(i).number_value(scope).unwrap_or(0.0));
    let at = between_viewports(scope, cid, holder, at);
    let items = [f64::from(holder), at[0], at[1]].map(|v| v8::Number::new(scope, v).into());
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.pointerIn(node, x, y) -> where the point (`x`, `y`) of the calling realm's viewport is in that of `node`'s realm,
// `[realm, x, y]`, undefined for the calling one's own.
fn point_in_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(realm) = crate::node_handle::nid_of(scope, args.get(0)).and_then(|n| crate::dom::dom(scope).arena.get(n)).map(|n| n.realm).filter(|&realm| realm != cid) else { return };
    let at = [1, 2].map(|i| args.get(i).number_value(scope).unwrap_or(0.0));
    let at = between_viewports(scope, cid, realm, at);
    let items = [f64::from(realm), at[0], at[1]].map(|v| v8::Number::new(scope, v).into());
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// The point `at` of realm `from`'s viewport in realm `to`'s, in whole pixels: out through the frames around the one and in
// through those around the other.
fn between_viewports(scope: &mut v8::PinScope<'_, '_>, from: i32, to: i32, mut at: [f64; 2]) -> [f64; 2] {
    let arena = &crate::dom::dom(scope).arena;
    let (out, into) = (containers_around(arena, from), containers_around(arena, to));
    for (container, realm) in out {
        at = from_viewport(scope, realm, container, at, crate::geometry::point_around_frame);
    }
    for (container, realm) in into.into_iter().rev() {
        at = from_viewport(scope, realm, container, at, crate::geometry::from_frame_origin);
    }
    at.map(f64::floor)
}
// The frame elements realm `realm`'s document is in, the innermost first, each with the realm of the document it is in.
fn containers_around(arena: &RealmArena, realm: i32) -> Vec<(NodeId, i32)> {
    let around = |realm: i32| arena.live_container(realm).and_then(|c| Some((c, arena.get(c)?.realm)));
    std::iter::successors(around(realm), |&(_, realm)| around(realm)).collect()
}
// __dom.pointerInPage(x, y) -> where the point (`x`, `y`) of the calling realm's viewport, a frame's, is in the outermost
// document around it, `[realm, x, y]`; undefined for a document in no frame, or in one that has no box.
fn in_page_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let at = [0, 1].map(|i| args.get(i).number_value(scope).unwrap_or(0.0));
    let Some((page, at)) = in_page(scope, cid, at) else { return };
    let items = [f64::from(page), at[0], at[1]].map(|v| v8::Number::new(scope, v).into());
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
fn in_page(scope: &mut v8::PinScope<'_, '_>, cid: i32, mut at: [f64; 2]) -> Option<(i32, [f64; 2])> {
    let containers = containers_around(&crate::dom::dom(scope).arena, cid);
    let &(_, page) = containers.last()?;
    for (container, realm) in containers {
        at = carried(scope, realm, container, at, crate::geometry::point_around_frame)?;
    }
    Some((page, at.map(f64::floor)))
}
// The point `at` carried by `carry` between the viewport of the document of the frame element `container`, laid out in realm
// `realm`, and that realm's — itself where the element has no box.
fn from_viewport(scope: &mut v8::PinScope<'_, '_>, realm: i32, container: NodeId, at: [f64; 2], carry: Carry) -> [f64; 2] {
    carried(scope, realm, container, at, carry).unwrap_or(at)
}
type Carry = fn(&RealmArena, NodeId, f64, f64) -> Option<[f64; 2]>;
fn carried(scope: &mut v8::PinScope<'_, '_>, realm: i32, container: NodeId, at: [f64; 2], carry: Carry) -> Option<[f64; 2]> {
    let entered = crate::dom::dom(scope).arena.cur();
    let carried = crate::walk_ops::lay_out_around(scope, realm, container).ok().and_then(|_| {
        let arena = crate::dom::dom(scope).arena.enter_known(realm)?;
        carry(arena, container, at[0], at[1])
    });
    crate::dom::dom(scope).arena.enter(entered);
    carried
}
// __dom.pointerOutside(x, y) -> where the point (`x`, `y`) of the calling realm's viewport is in its container's document,
// `[x, y]`, the pointer not over the container there yet; undefined where it is, or for a document in none.
fn outside_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let d = crate::dom::dom(scope);
    if cid == 0 || !crosses(&d.mouse) {
        return;
    }
    let Some(container) = d.arena.live_container(cid) else { return };
    let Some(parent) = d.arena.get(container).map(|n| n.realm) else { return };
    if d.arena.realm_state(parent).is_none_or(|st| st.hover == Some(container)) {
        return;
    }
    let at = [0, 1].map(|i| args.get(i).number_value(scope).unwrap_or(0.0));
    let items = from_viewport(scope, parent, container, at, crate::geometry::point_around_frame).map(|v| v8::Number::new(scope, v).into());
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.pointerLeaves(nid, into, x, y) -> the documents of frames the pointer leaves as it comes to `nid` of the calling
// realm's at (`x`, `y`) — on into the one that shows there, where `into` — innermost first, `[realm, x, y, …]`: each its
// realm and that point in its viewport; undefined for none.
fn leaves_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let d = crate::dom::dom(scope);
    let hovered = |arena: &RealmArena, realm: i32| arena.realm_state(realm).and_then(|st| st.hover);
    let Some(mut container) = hovered(&d.arena, cid).filter(|&h| d.arena.frame_realm(h).is_some()) else { return };
    let to = crate::dom::nid_arg(scope, &args, 0);
    if to == Some(container) && args.get(1).is_true() || !crosses(&crate::dom::dom(scope).mouse) {
        return;
    }
    let mut at = [2, 3].map(|i| args.get(i).number_value(scope).unwrap_or(0.0));
    let (mut realm, mut left) = (cid, Vec::new());
    while let Some(child) = crate::dom::dom(scope).arena.frame_realm(container) {
        at = from_viewport(scope, realm, container, at, crate::geometry::from_frame_origin);
        let Some(over) = hovered(&crate::dom::dom(scope).arena, child) else { break };
        left.push([f64::from(child), at[0].floor(), at[1].floor()]);
        (container, realm) = (over, child);
    }
    if left.is_empty() {
        return;
    }
    let items: Vec<v8::Local<v8::Value>> = left.iter().rev().flatten().map(|&v| v8::Number::new(scope, v).into()).collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// What keeps a press of the primary button at the viewport point `point` on `target` from being a drag, where HTML
// leaves it to the platform and html/editing/dnd/interactiveelements and one browser agree (real input, 2026-12-09):
// - a press on the BORDER of a text control — or of an editable element that is itself the draggable one — is no
//   drag, wherever the pointer goes: Firefox, and the WPT (six text fields and textareas, in a draggable element or
//   draggable) — Chrome drags. An editable element in a draggable one drags from its border in both, against the WPT. Nor
//   is one on a list box's, in the WPT; pressed on an option, a group's label or no row, it is dragged (Chrome, Firefox);
// - a press on the TEXT of a textarea or an editable element selects it, never a drag: Chrome, and the WPT (a textarea,
//   an editable element in a draggable one, a draggable textarea; a draggable editable element in Firefox too) —
//   Firefox drags. Not in a text field, which both browsers drag from wherever it is pressed, as they do a textarea or
//   an editable element pressed off its text. The editor is all this finds; whether the press is on its text is read
//   as the drag would begin (`read_press_text`).
// None for a disabled control, which both browsers drag from. The border's element, and the editor.
fn press_holds(arena: &RealmArena, target: NodeId, (x, y): (f64, f64)) -> (Option<NodeId>, Option<NodeId>) {
    let Some(node) = arena.get(target).filter(|n| n.kind == crate::dom::NodeKind::Element) else { return (None, None) };
    let textarea = node.is_html_named("textarea");
    let control = textarea || (node.is_html_named("input") && node.input_has(crate::input_types::TEXTUAL));
    if control && arena.is_actually_disabled(target) {
        return (None, None);
    }
    let editor = if textarea { Some(target) } else if control { None } else { arena.editing_host(target) };
    let bordered = control || arena.is_list_box(target) || (editor == Some(target) && crate::reflect::draggable(arena, target));
    (bordered.then_some(target).filter(|&t| on_border(arena, t, x, y)), editor)
}
// The drag of `source` begins unless the press was on its editor's text (`press_holds`), the text geometry current.
fn read_press_text(scope: &mut v8::PinScope<'_, '_>, source: NodeId) {
    let mouse = &crate::dom::dom(scope).mouse;
    let (cid, (x, y), editor) = (mouse.cid, mouse.press_point, mouse.press_editor);
    let on_text = editor.is_some_and(|editor| crate::text_geometry::with_text(scope, cid, |arena, g| arena.text_at(g, x, y, editor)).unwrap_or(false));
    if !on_text {
        crate::dom::dom(scope).mouse.steps.push_front(Step::DragBegin(source, false));
    }
}
// The press of the primary button on what is selected in the document, whose selection's state `selection` is, the text geometry
// current: on a text of it, or an image it holds.
fn press_on_selection(scope: &mut v8::PinScope<'_, '_>, selection: v8::Local<'_, v8::Value>) -> Option<PressedSelection> {
    let mouse = &crate::dom::dom(scope).mouse;
    let (cid, (x, y), at) = (mouse.cid, mouse.point, mouse.at?);
    if mouse.button != 0 || mouse.detail != 1 || mouse.held & crate::keys::SHIFT != 0 {
        return None;
    }
    let range = crate::selection::caret_points(scope, cid, selection).1.filter(|[start, end]| start != end)?;
    let arena = crate::dom::realm(scope, cid);
    if arena.get(at).is_some_and(|n| n.is_html_named("img")) {
        let place = (arena.parent_of(at)?, arena.child_index(at) as u32);
        return (inside(arena, range, place) && inside(arena, range, (place.0, place.1 + 1))).then_some(PressedSelection { node: at, at: place, range });
    }
    crate::walk_ops::lay_out_around(scope, cid, at).ok()?;
    let place = crate::text_geometry::caret_in(scope, cid, x, y, at);
    let on_text = crate::text_geometry::with_text(scope, cid, |arena, g| arena.text_at(g, x, y, at)).unwrap_or(false);
    let arena = crate::dom::realm(scope, cid);
    (on_text && !arena.is_element(place.0) && inside(arena, range, place)).then_some(PressedSelection { node: place.0, at: place, range })
}
// The caret a press places, or a selection it drags, the text geometry current: where the pointer is in what it is at
// (text_geometry.rs `caret_in`), where that is in the editing host pressed still — a listener of the press may have
// moved what is there — or, of a press in none, in the page's text: at the start of what is pressed where the nearest
// text is a control's or none a user selects.
fn place_caret(scope: &mut v8::PinScope<'_, '_>, placing: Placing) {
    let mouse = &crate::dom::dom(scope).mouse;
    let (cid, (x, y)) = (mouse.cid, mouse.point);
    let Some(at) = mouse.at.filter(|&at| crate::dom::dom(scope).arena.is_connected(at)) else { return };
    let (node, offset) = crate::text_geometry::caret_in(scope, cid, x, y, at);
    let d = crate::dom::dom(scope);
    let (arena, mouse) = (&d.arena, &mut d.mouse);
    // (…a text control a script has focused since selects in its value, and the press no further: Chrome, Firefox)
    if placing == Placing::Drag && arena.realm_state(cid).and_then(|realm| realm.focus).is_some_and(|focus| is_text_control(arena, focus)) {
        mouse.selecting = None;
        return;
    }
    let host = match (placing, mouse.selecting) {
        (Placing::Press(host), _) => host,
        (Placing::Drag, Some(selecting)) => selecting.host,
        _ => return,
    };
    let element = |node: NodeId| if arena.is_element(node) { Some(node) } else { arena.parent_of(node) };
    let placeable = |el: NodeId| arena.editing_host(el) == host && (host.is_some() || holds_caret(arena, el, placing == Placing::Drag));
    let pressed = |mouse: &MousePointer| mouse.at.filter(|_| placing == Placing::Press(None)).map(|at| (at, 0));
    let Some((node, offset)) = Some((node, offset)).filter(|&(n, _)| element(n).is_some_and(placeable)).or_else(|| pressed(mouse)) else { return };
    // (…Shift on a link is the link's: Chrome, Firefox)
    let in_link = mouse.at.is_some_and(|at| std::iter::successors(Some(at), |&n| crate::geometry::flat_parent(arena, n)).any(|n| arena.get(n).is_some_and(|d| d.is_hyperlink())));
    let extends = placing == Placing::Drag || (mouse.held & crate::keys::SHIFT != 0 && !in_link && !mouse.focus_selected);
    if mouse.selecting.is_some_and(|s| s.at == (node, offset)) {
        return;
    }
    mouse.selecting = Some(Selecting { host, at: (node, offset) });
    // (…another button's in what is selected leaves it selected: a context menu's to act on — Chrome, Firefox)
    let place = if placing == Placing::Drag {
        Step::Extend
    } else if extends {
        Step::PressExtend
    } else if mouse.button != 0 {
        Step::CollapseOutside
    } else {
        Step::Collapse
    };
    mouse.steps.push_front(place(node, offset));
}
// …in the value of a text control, where the pointer is in it: as it is pressed (`Placing::PressControl`), for the caret its
// focus is followed by (`MousePointer::press_in_control`) — before the page hears of the press, whose listeners and `:focus`
// style may move the text (Chrome and Firefox, 2026-12-25) — and as that press moves, the selection extended to there.
fn place_in_control(scope: &mut v8::PinScope<'_, '_>, control: NodeId, drag: bool) {
    let mouse = &crate::dom::dom(scope).mouse;
    let (cid, (x, y)) = (mouse.cid, mouse.point);
    if !crate::dom::dom(scope).arena.is_connected(control) {
        return;
    }
    // (…at 0 where it shows no value: empty, its placeholder)
    let (holder, at) = crate::text_geometry::caret_in(scope, cid, x, y, control);
    let at = if holder == control { at } else { 0 };
    let on_text = !drag && holder == control && crate::text_geometry::with_text(scope, cid, |arena, g| arena.text_at(g, x, y, control)).unwrap_or(false);
    let d = crate::dom::dom(scope);
    if !drag {
        d.mouse.pressed_text = on_text;
        d.mouse.pressed_at = at;
        d.mouse.on_part = d.arena.enter_known(cid).and_then(|arena| part_at(arena, control, (x, y))).map(|part| (control, part));
        return;
    }
    let Some(ControlPress { selecting: InControl::From(start, end), .. }) = d.mouse.in_control else { return };
    if let Some(step) = d.mouse.select_in_control(&mut d.arena, control, (start, end), at) {
        d.mouse.steps.push_front(step);
    }
}
// Is the viewport point (`x`, `y`) in `id`'s border box and outside its padding box?
fn on_border(arena: &RealmArena, id: NodeId, x: f64, y: f64) -> bool {
    let Some([left, top, w, h]) = crate::geometry::rendered_box(arena, id) else { return false };
    let [_, _, _, _, bt, br, bb, bl, ..] = crate::geometry::edges(arena, id).unwrap_or([0.0; 12]);
    let inside = |l: f64, t: f64, r: f64, b: f64| x >= l && x < r && y >= t && y < b;
    inside(left, top, left + w, top + h) && !inside(left + bl, top + bt, left + w - br, top + h - bb)
}

// The pointer's drag is over where the document it was begun in is gone — navigated away from, reloaded, its frame
// removed, the session reset: no document is left to fire `dragend` in (HTML ends a drag with its source's document),
// its drag data store is let go of and no button is held. Asked as a realm goes (`realm_gone`) and before every gesture,
// which finds a realm that began again under its own number.
// A drag given up whose end a listener kept from being dispatched (`ending`) is let go of the same way.
fn end_stale_drag(scope: &mut v8::PinScope<'_, '_>) {
    let d = crate::dom::dom(scope);
    if d.mouse.ending.is_some() || d.mouse.drag.as_ref().is_some_and(|drag| d.arena.get(drag.document).is_none()) {
        end_drag_silently(scope);
    }
}
fn end_drag_silently(scope: &mut v8::PinScope<'_, '_>) {
    let mouse = &mut crate::dom::dom(scope).mouse;
    let dropped = [mouse.drag.take(), mouse.ending.take()];
    mouse.steps.clear();
    mouse.let_go();
    for drag in dropped.into_iter().flatten() {
        let store = v8::Local::new(scope, drag.store);
        crate::drag_data_store::end_drag(scope, store);
    }
}
// Realm `cid` is gone, or begins again: a drag begun in it is over (`end_stale_drag`), and a range slid in it.
pub(crate) fn realm_gone(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let mouse = &mut crate::dom::dom(scope).mouse;
    if mouse.press_cid == cid {
        mouse.sliding = None;
    }
    if mouse.drag.iter().chain(&mouse.ending).any(|drag| drag.realm == cid) {
        end_drag_silently(scope);
    }
}

// __dom.pointerNext(canceled[, dataTransfer, store]) -> the gesture's next step, the event last handed out `canceled` or
// not — a CARET's and a SELECTED's answered with the document's selection too, a DRAG_BEGIN with the drag's DataTransfer, its
// store and what it is of (markup, text); its answer at its end.
fn next_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    let canceled = args.get(0).is_true();
    let d = crate::dom::dom(scope);
    if let Some((source, selected)) = d.mouse.beginning.take() {
        let [markup, text] = [args.get(3), args.get(4)].map(|v| if v.is_string() { crate::dom::utf16_arg(scope, v) } else { Vec::new() });
        begin_drag(scope, source, selected, args.get(1), args.get(2), markup, text);
    } else if let Some(source) = d.mouse.reading.take() {
        read_press_text(scope, source);
    } else if let Some(placing) = d.mouse.placing.take() {
        match placing {
            Placing::PressControl(control) => place_in_control(scope, control, false),
            Placing::DragControl(control) => place_in_control(scope, control, true),
            Placing::Press(_) | Placing::Drag | Placing::Selected => {
                d.mouse.focus_selected |= canceled;
                let on_selection = if placing == Placing::Drag { None } else { press_on_selection(scope, args.get(1)) };
                if on_selection.is_none() && placing != Placing::Selected {
                    place_caret(scope, placing);
                }
                if placing != Placing::Drag {
                    crate::dom::dom(scope).mouse.on_selection = on_selection;
                }
            }
        }
    } else if let Some((ty, target)) = d.mouse.last_drag.take() {
        drag_fired(scope, ty, target, canceled);
    } else {
        d.mouse.take_outcome(canceled);
    }
    answer_next(scope, rv);
}

// A drag of `source` begun (HTML's drag-and-drop initiation), or of what is selected there: its store in read/write mode, seeded
// with what the user agent drags — a selection's markup and text, a control's text alone; of a link or an image its URL
// (drag_and_drop.rs `dragged_url`) and its markup — and `dragstart` to fire at the source node.
fn begin_drag(scope: &mut v8::PinScope<'_, '_>, source: NodeId, selected: bool, transfer: v8::Local<'_, v8::Value>, store: v8::Local<'_, v8::Value>, markup: Vec<u16>, text: Vec<u16>) {
    crate::drag_data_store::begin_drag(scope, store);
    let cid = crate::dom::dom(scope).mouse.cid;
    let selection = if selected { selection_dragged(scope, source) } else { crate::drag_and_drop::image_dragged(&crate::dom::dom(scope).arena, source) };
    let control = selection.filter(|s| s.range[0].0 == source && crate::dom::dom(scope).arena.is_element(source) && selected && !s.image);
    let seeds = if control.is_some() {
        vec![("text/plain", crate::dom::realm(scope, cid).selected_text(source).unwrap_or_default().encode_utf16().collect())]
    } else if selected {
        vec![("text/html", markup), ("text/plain", text)]
    } else if let Some(url) = crate::drag_and_drop::dragged_url(scope, cid, source) {
        let url: Vec<u16> = url.encode_utf16().collect();
        vec![("text/uri-list", url.clone()), ("text/plain", url), ("text/html", markup)]
    } else {
        Vec::new()
    };
    crate::drag_data_store::seed(scope, store, seeds);
    let (transfer, store) = (v8::Global::new(scope, transfer), v8::Global::new(scope, store));
    let d = crate::dom::dom(scope);
    let document = d.arena.realm_document(cid).unwrap_or(source);
    d.mouse.drag = Some(Drag { source: Some(source), selection, moved: None, current: None, transfer, store, operation: false, fired: None, realm: cid, document });
    let mouse = &mut d.mouse;
    mouse.steps.push_back(Step::Drag("dragstart", source, None));
}
// The selection a drag of `source` is of: what is selected in the control it is, or what the press was on (`on_selection`).
fn selection_dragged(scope: &mut v8::PinScope<'_, '_>, source: NodeId) -> Option<DraggedSelection> {
    let d = crate::dom::dom(scope);
    let (arena, mouse) = (&mut d.arena, &d.mouse);
    if is_text_control(arena, source) {
        let selected = arena.text_selection(source).0;
        let editor = Some(source).filter(|&c| arena.get(c).is_some_and(|n| !n.is_read_only()) && !arena.is_actually_disabled(c));
        return Some(DraggedSelection { editor, range: [(source, selected.start), (source, selected.end)], image: false });
    }
    let range = mouse.on_selection?.range;
    let [start, end] = range.map(|(node, _)| arena.editing_root(node));
    Some(DraggedSelection { editor: start.filter(|_| start == end), range, image: false })
}

// A DND event fired, `canceled` or not: "fire a DND event"'s steps after the dispatch (the current drag operation, the
// store's mode) — a canceled `drag` leaving no drag operation, an uncanceled `dragover` or `drop` over what the user edits
// one of inserting the drag's data there (`drop_place`) — and what the event leaves the pointer to do (`drag_outcome`).
fn drag_fired(scope: &mut v8::PinScope<'_, '_>, ty: &'static str, target: NodeId, canceled: bool) {
    let Some(store) = crate::dom::dom(scope).mouse.drag.as_ref().map(|d| d.store.clone()) else { return };
    let store = v8::Local::new(scope, store);
    let mouse = &crate::dom::dom(scope).mouse;
    let (cid, point) = (mouse.cid, mouse.point);
    let place = if matches!(ty, "dragover" | "drop") && !canceled { crate::drag_and_drop::drop_place(scope, store, target, cid, point) } else { None };
    let default = place.as_ref().map(|place| place.from.is_some() && crate::dom::dom(scope).mouse.held & crate::keys::CTRL == 0);
    let moves = crate::drag_data_store::event_fired(scope, store, ty, canceled, default);
    if ty == "drag" && canceled {
        crate::drag_data_store::no_operation(scope, store);
    }
    let operation = crate::drag_data_store::has_operation(scope, store);
    let d = crate::dom::dom(scope);
    if let Some(drag) = &mut d.mouse.drag {
        drag.operation = operation;
        if let Some(place) = place.filter(|_| ty == "drop") {
            let from = place.from.filter(|_| moves);
            drag.moved = from;
            // (…nothing dragged out of the document last is undone with what this one inserts, where it moves nothing)
            d.arena.histories.end_drag();
            d.mouse.steps.push_front(Step::Insert(DropPlace { from, image: place.image.filter(|_| moves), ..place }));
        }
    }
    if let Some(arena) = d.arena.enter_known(cid) {
        d.mouse.drag_outcome(arena, ty, target, canceled);
    }
}

// Element's pointer capture (Pointer Events §10.2) of the pointer `pointerId` — the mouse's, 1, the only pointer there is:
// another a NotFoundError, an element in no document an InvalidStateError, none taken while no button is held ("fails
// silently": Chrome) — and its release, nothing where the element does not have it.
const MOUSE_POINTER_ID: f64 = 1.0;
// Whether the op's pointer, its second argument, is the mouse's — the NotFoundError thrown where it is none.
fn is_active_pointer(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>) -> bool {
    let active = args.get(1).number_value(scope) == Some(MOUSE_POINTER_ID);
    if !active {
        crate::clone::throw_named(scope, "NotFoundError", "No active pointer with the given id is found.");
    }
    active
}
// __dom.setPointerCapture(element, pointerId)
fn set_capture_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if !is_active_pointer(scope, &args) {
        return;
    }
    let id = crate::node_handle::nid_of(scope, args.get(0));
    let d = crate::dom::dom(scope);
    let Some(id) = id.filter(|&id| d.arena.is_connected(id)) else {
        return crate::clone::throw_named(scope, "InvalidStateError", "The element is not connected.");
    };
    // (…none where no button is held, nor of an element of a document the pointer's gesture is not in: §10.2 "the
    // element's node document is not the active document of the pointer")
    if d.mouse.buttons != 0 && d.arena.get(id).is_some_and(|n| n.realm == d.mouse.cid) {
        d.mouse.pending_capture = Some(id);
    }
}
// __dom.releasePointerCapture(element, pointerId)
fn release_capture_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if !is_active_pointer(scope, &args) {
        return;
    }
    let id = crate::node_handle::nid_of(scope, args.get(0));
    let mouse = &mut crate::dom::dom(scope).mouse;
    if id.is_some() && mouse.pending_capture == id {
        mouse.pending_capture = None;
    }
}
// __dom.hasPointerCapture(element, pointerId) -> whether the element is the pointer's pending capture target.
fn has_capture_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = crate::node_handle::nid_of(scope, args.get(0));
    let mine = args.get(1).number_value(scope) == Some(MOUSE_POINTER_ID);
    rv.set_bool(mine && id.is_some() && crate::dom::dom(scope).mouse.pending_capture == id);
}

// The subtree of `node` taken out of its tree: an element in it that has the pointer captured, or is to, does no longer, put back at
// once or not (Chrome 159, Firefox 162; a `moveBefore()` keeps it). What the capture's loss tells is the next pointer event's.
pub(crate) fn removed(scope: &mut v8::PinScope<'_, '_>, node: NodeId) {
    let dom = crate::dom::dom(scope);
    if dom.mouse.pending_capture.is_some_and(|c| dom.arena.shadow_including_ancestor(node, c)) {
        dom.mouse.pending_capture = None;
    }
}

// __dom.pointerOrientation(tiltX, tiltY, altitudeAngle, azimuthAngle) -> Float64Array [tiltX, tiltY, altitudeAngle,
// azimuthAngle] (`orientation`; undefined for a member not given).
fn orientation_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let mut given = [None; 4];
    for (i, g) in given.iter_mut().enumerate() {
        let v = args.get(i as i32);
        if !v.is_undefined() {
            *g = v.number_value(scope);
        }
    }
    let answer = orientation(given[0], given[1], given[2], given[3]);
    rv.set(crate::dom::f64_array(scope, &answer).into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_either_way() {
        assert_eq!(orientation(None, None, None, None), [0.0, 0.0, FRAC_PI_2, 0.0]);
        assert_eq!(orientation(Some(0.0), Some(90.0), None, None), [0.0, 90.0, 0.0, FRAC_PI_2]);
        let [_, _, altitude, azimuth] = orientation(Some(45.0), Some(45.0), None, None);
        assert!((azimuth - PI / 4.0).abs() < 1e-12 && (altitude - (1.0 / 2f64.sqrt()).atan()).abs() < 1e-12);
        assert_eq!(orientation(None, None, Some(0.0), Some(PI)), [-90.0, 0.0, 0.0, PI]);
        assert_eq!(orientation(None, None, Some(FRAC_PI_2 / 2.0), Some(0.0))[..2], [45.0, 0.0]);
    }
}
