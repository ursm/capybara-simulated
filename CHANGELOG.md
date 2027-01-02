# Changelog

## Unreleased

### Screenshots

- **An emoji is in its colours**, and so is any glyph of a colour font (`COLR`, version 0 and 1, `CBDT` and `sbix`), in a page's
  text, a canvas's and an SVG's, where each was a shape in the text's colour. An underline goes on under an emoji.
- **`font-palette` and `@font-palette-values`** pick a colour font's palette and override its colours.
- **`-webkit-text-stroke` is drawn along the outline of the letters**, and so is a canvas's `strokeText`, with its `lineWidth`,
  `lineJoin` and dashes, over the fill or under it as `paint-order` has it. Each was the letters filled.
- Emphasis marks (`text-emphasis`) are drawn, an emoji too, and make room for themselves in the line — in a file input and a date's
  as well.
- Arabic, and emoji joined into one (`👨‍👩‍👧`), stay joined under `letter-spacing`.
- The `text-shadow` of a vertical text is as far across the page and down it as it says: it was turned with the line.
- A `@font-face` with an empty family name is used by a `font-family` of `''`.
- A keycap emoji (`1️⃣`) stays whole under `letter-spacing`.
- The marks and kana of upright vertical text (`text-orientation: upright`: `ー`, `「`, `、`) are in their vertical forms, and
  an upright character is on the middle of its line whatever the font.
- An SVG text has its `text-shadow`, an emoji's too.
- Bold or italic text in a script its font lacks is bold or slanted, and no longer drawn plain.
- A line cut by `text-overflow: ellipsis`, or by another string, ends in it, and so does the last line `-webkit-line-clamp` shows:
  the text was cut off at the box's edge.
- An image or an inline-block that leaves the ellipsis no room is hidden by it, the lines of a vertical block have one, so has a line
  whose padding alone goes past its box, and `text-overflow` takes two values, one for each side.
- The option a drop-down shows with `text-align: right` is beside its arrow, not under it.
- **`url(file.svg#id)` names a filter, a clip, a mask, a marker, a gradient or a pattern of another file**, and an `offset-path` a shape
  of one, where only the page's own were found. The file is fetched once, the page's `load` waits for it, and a click goes by the clip.
- **An SVG element is masked by an image or a gradient** (`mask-image`, with its position, size, repeat, boxes and compositing), where
  only a `<mask>` masked it.
- A filter is applied to a hidden SVG element and an empty `<g>`, and to a box though its `<filter>` is in an `<svg>` that is
  `display: none`.
- `feMorphology`, `feConvolveMatrix` (its `bias`, a `divisor` of 0), a negative `feDisplacementMap`, an `feOffset` with a subregion and
  `primitiveUnits="objectBoundingBox"` draw what browsers draw; a `feDisplacementMap` by the page's own pixels does nothing.
- A `<clipPath>` with a clipped child among several, one on a shape with markers or a `<foreignObject>`, and a basic shape on an SVG
  element (of its stroke box) clip where browsers do.
- **`image.svg#id` shows the part of an SVG image its URL names**: a `<view>`'s, an `svgView(…)`'s or `#xywh=…`'s, with what `:target`
  styles in it. The fragment did nothing.
- A mask on an inline box shows the blocks in it, which it hid.
- `currentScale` and `currentTranslate` magnify and pan an `<svg>`, in its elements' boxes and in where a click lands too.
- An SVG `<pattern>` of an enormous tile no longer ends the process.
- A web font used only by the text of a `<clipPath>`, a `<mask>`, a `<pattern>` or a `<marker>` is loaded.
- An SVG file shown as the page is clipped to its `width` and `height`.
- An SVG element's `clip-path` of a basic shape has smooth edges, where a circle's was a polygon's; and an `inset()` larger than its box
  is not made smaller, as in Chrome and Firefox.
- **`background-clip: border-area`** draws a background in the borders' place, alone or with `text`, and `text-decoration: spelling-error`
  and `grammar-error` draw the browser's own marks.
- A float is drawn over the block a link beside it is broken around, and takes the click there; and the link's own lines over both.
- **A text takes the hit over a box that comes after its own block and overlaps it**, as it is drawn: `elementFromPoint()` and a click
  land on it, as in Chrome and Firefox — and so does one out of its own block, in a fieldset, a table or a `display: contents` element,
  or in an anonymous flex or grid item, and a shape out of its `<svg>`. `elementsFromPoint()` lists boxes: an element by its own box
  and not by its text, again where another's box is between two of its own, and no row of a table.
- The text of a page is drawn in the order of its elements, so that what is left of an inline box after a block in it is over that block's
  text, as a click has it.

### Layout

- A `<video>` that has not loaded and has only a ratio, by its `aspect-ratio` or by its `width` and `height` attributes under
  `width: auto; height: auto`, is as wide as the room there is, and so are an `<svg>` with an `aspect-ratio` alone, which was
  300 wide, and a floated one with a `viewBox` alone, which was 0 wide.
- **The lines beside a float go round its `shape-outside`** — a basic shape, `path()` and `shape()` too, `margin-box` and the
  other boxes with their rounded corners, a gradient or an image by its transparency (`shape-image-threshold`) — with its
  `shape-margin`; they went round its box. The image is asked for with CORS, and the page's `load` waits for it.
- A line that comes out taller than its text, with an image in it, and is so beside another float is narrowed by that float too.
- **Ruby is laid out**: the `<rt>` of a `<ruby>` is over its base, small, and not in the line after it — paired with it, making room
  in its line, on the side `ruby-position` says, spread by `ruby-align` and hanging over the text beside it by `ruby-overhang` — so
  is what is written with `<rb>`, `<rtc>` or the `ruby` displays. A click on an annotation, its boxes and its carets are where it is
  painted.
- A line is justified inside a ruby's base too, a ruby on a `::first-line` is in its font, a float in one goes to the side of its
  block, the bases under an `<rtc>` break between them, and white space alone in an `<rb>` or between two `<rt>`s has its width.
- **A variable font is measured and drawn at the instance the style asks for**: `font-weight`, `font-stretch`, `font-style` and the
  size (`font-optical-sizing`) set its axes, within the ranges its `@font-face` declares, and `font-variation-settings`, the
  rule's and the property's, over them — in text, in line heights, `ch` and `ex`, on a canvas and in screenshots. It was at
  its default whatever the weight, so text in one is now wider or narrower. An installed variable font is set at its nearest named
  instance, as in Chrome and Firefox, and nothing is emboldened or slanted that the font has an axis for.
- Text of `text-orientation: upright` runs from the top down whatever its script or its `direction`: Hebrew ran from the bottom up.
- The text of `<input type=number>` keeps off the spinner, 15px at the end of the field, but under `appearance: textfield`
  or with its `::-webkit-inner-spin-button` hidden.
- A keycap's mark after a digit with no variation selector (`1⃣`) has its width.
- **`font-size-adjust` is applied**: text, `ex`, `ch` and `cap`, line heights and optical sizing go by the adjusted size. Where a
  font does not say how high its `x` or its capitals are, `ex` and `cap` are measured of the letters.
- **A character none of its `font-family` has is set in Times New Roman where that has it**, as in Chrome and Firefox, and only then in
  another installed font: Hebrew, Greek and Cyrillic in a CJK font were as wide as a monospace font's.
- **`text-align-last` and `text-justify` are laid out**: the last line of a block, and one before a forced break, is aligned as it says.
  A justified line has room beside each ideograph, kana and symbol, as in Chrome, and not at its spaces alone; `text-justify:
  inter-character` puts it at every character, and `none` nowhere.
- A line with emphasis marks is as much higher as the marks need, where its `line-height` leaves them no room.
- The line of a text field, a drop-down or a button `<input>` has that room too, and its marks show.
- An upright character of a vertical text (`text-orientation: upright`) goes as far down as it is high, and not as it is wide.
- A float in the middle of a word takes the word down with it, to the next line or below the float in its way, where the line it
  narrows no longer holds the word.
- A flex item's `max-width` limits the room it gets and not what it gives up as the row shrinks, nor does its `max-height` in a
  column, and no item is smaller than its padding and borders. An image button (`<input type=image>`) with a height and an `aspect-ratio` is as wide as that says.
- A flex item in a column is no taller than its content for a `max-height: min-content`, whatever height it declares.
- A box with a `max-height` in columns ends there, however much the breaks in it leave empty.
- A box with an `aspect-ratio` is no shorter than its padding and borders, which a flex item in a column flexes from, and a table's
  width comes of its `min-height` through its ratio.
- An inline box of `line-height: 0` with a `vertical-align` of `top` or `bottom` moves with what is in it.
- **A `content-visibility: auto` section far from the viewport is laid out as a browser does it**: 0 tall, or its
  `contain-intrinsic-size`, until it comes within one and a half viewports, and as tall as it last was once it has been seen. The focus,
  the selection, a dialog of it, `scrollIntoView()` and a link to a fragment show it, and `contentvisibilityautostatechange` tells of
  it. A test finds, reads, clicks and fills in what is in one as before, but where a skipped section clips its contents
  (`overflow: hidden`), which are not visible until the page has scrolled there, as through Selenium.
- A table with a `<textarea>` or an `<input>` that a script put an element in no longer leaves the page with no layout.
- `contain-intrinsic-size: auto …` remembers the size a box had, for `content-visibility: hidden` too.
- **What `content-visibility` skips is laid out when something asks where it is, not before**: a page of 1,000 `auto` cards takes less
  time than one of plain cards. Until then nothing in a skipped box makes it scroll, is snapped to or has its font fetched.
- `innerText` is the text of a `<script>` or a `<style>` that is shown, and none of what is written in a `<textarea>` or an image; and an
  image, a canvas or a control shown as a block is on a line of its own there.
- What reaches out of a `contain: layout` box no longer makes the box round it scroll.
- A scroll snap container snaps again each time a transform moves what it is snapped to.
- A page a scroll-driven animation lays out by turns as scroll anchoring moves it comes to rest, as in Firefox; it kept a waiting
  finder busy.
- **A percentage height in a page with no doctype** is of the nearest box up from it that has a height, past those of `height: auto`, as in
  Chrome and Firefox.
- Flex items whose widths add up to their row's but for the last digits of a sum stay on one line.
- A picture with a ratio and no size, in a vertical grid or flex container, takes its room down the page, not across it.
- **In a page with no doctype** the margin of the first paragraph, list or heading of the `<body>` or a cell goes, and that below a cell's
  last paragraph, and a line of images alone is as tall as they are, as in Chrome and Firefox.
- A percentage height in a `<ruby>` is of the block around it.
- In columns, the floats after a `break-after: column` box are in the next column where a block that clears them follows, and that
  block is below them.
- A link around a block, in vertical writing, has the rectangles the browsers give it.
- An `IntersectionObserver` in a frame of another site sees only what the page shows of the frame: nothing of one turned on its edge.
- A float taller than its column, before a box that breaks the column, goes on in the next column beside what follows the break.
- A `position: sticky` box sticks along each axis to the nearest box that scrolls in it: one that scrolls across alone does not hold
  it down the page.
- A `<fieldset>` of `display: inline` has the width and height it declares.
- A range input of a percentage height shrinks in a flex column, as in Chrome and Firefox.
- An `<embed>` with a `type` and no `src` has its box.
- An item of a percentage size in an intrinsic grid track is aligned by the baseline of its text, as in Chrome and Firefox.
- **`flex-wrap: balance`** and `flex-line-count` (CSS Flexbox 2) even out the lines of a wrapping flex container, as in Chrome.
- A right-to-left line beside a float wider than the block starts at the float's edge, as in Chrome and Firefox.
- The `width` or `height` of an `<svg>` or a `<use>` that a script sets negative (`svg.width.baseVal.value = -7`) is 0, as in Chrome and
  Firefox; and an `<svg>` of a `width` or `height` of 0 and a `viewBox` goes by the ratio of that where CSS says `auto`.
- A replaced element of `width: 0` and a `min-width` is as tall as its ratio makes it of that, and one of `height: 0` and a `min-height` as
  wide; and an `<svg>` of a height alone is as wide as its `aspect-ratio` has it.
- `zoom` on a canvas, a video, an image, an `<iframe>`, an `<object>` or an image a background, a mask or `content` shows zooms its
  natural size too, and the page in a zoomed frame keeps its own pixels (`innerWidth`, media queries, `elementFromPoint`), with a
  `devicePixelRatio` of the zoom, which `(resolution)` and a `srcset` go by, and is scrolled to where it is. The `innerWidth` and
  `innerHeight` of a frame of a fraction of a pixel are whole numbers.
- An `<object>` that names no resource, or whose resource failed, is its fallback: an inline box of what is in it, where it was 300x150.
- A box whose ratio makes its width of its height asks that much of a float round it, whatever keyword its `min-width` or `max-width` is,
  and a canvas of one side 0 has the ratio it declares.
- An inner `<svg>`'s and a `<use>`'s computed `width` and `height` are `auto` whatever their attributes, and an SVG element has its matrix in
  a viewport of no size.

### Styles

- **SVG's animation elements run**: `<animate>`, `<set>`, `<animateTransform>` and `<animateMotion>`, with their timing (`begin`, `end`,
  `repeatCount` and the rest, begun by one another, by events and by `beginElement()`), in what is drawn, clicked, measured and
  computed, and in `animVal`. `beginEvent`, `endEvent` and `repeatEvent` are fired, and an SVG clock can be paused and set.
- **A path's `d` goes from what its attribute says** in a CSS animation, a transition or `animate()`, and `transition: d` runs as a
  script sets the attribute. It jumped from no path.
- An `<svg>` hears `load`, as in Chrome.
- The computed `d` of a `<path>` is its attribute's path, and `d: none` draws nothing.
- **Scroll-driven animations**: `animation-timeline: scroll()` and `view()` have an animation as far on as the page is scrolled, or as
  the element is through the viewport; they ran by the clock, though `CSS.supports()` said they were known. `animation-timeline: none`
  holds one at its start.
- **`ScrollTimeline` and `ViewTimeline`**, as an animation's `timeline` or `animate()`'s, `Animation.timeline` of a CSS animation on
  one, and the times of an animation on one in percent (`CSSUnitValue`s), as in its events.
- **`animation-range`**, the timeline ranges (`entry 25%`) in `@keyframes` and in a script's keyframes, `rangeStart` and `rangeEnd`,
  and the timelines an element names: `scroll-timeline`, `view-timeline` and `timeline-scope`.
- The `elapsedTime` of an `animationiteration` as an animation goes back is that of the boundary it crosses, one iteration further on.
- An element taken out of the page and put elsewhere begins its CSS animations again and ends its transitions, as in a browser;
  they went on. `moveBefore()` keeps them.
- `::backdrop` is the box its own `inset`, `width`, `height`, margins, padding and borders make, drawn and clicked there, transformed
  and with its corners rounded; it always covered the viewport.
- `getAnimations({pseudoElement: '::before'})`.
- A page whose animations run on, or whose script writes a `style` attribute each frame, takes no more memory for it, and what a
  page's styles took is given back after it: 200 spinners took some 90 KB more each frame, kept by the pages after them.
- **`@container scroll-state(…)`**: a rule holds by the side a sticky container is stuck to (`stuck`), what one has to scroll to
  (`scrollable`), the way it was scrolled last (`scrolled`) and whether it is snapped (`snapped`), as of the page's last frame.
- A `@container` condition with a feature no browser knows holds for nothing, `not (…)` of one too.
- `style(--a: b)` leaves out the white space a value ends in, `var(--none, b )`; and a container broken over columns is as wide as a
  piece of it.
- `moveBefore()` keeps the scroll offsets of what it moves.
- A `Range` that ends at the end of an element's content has no client rect for that element's box.
- A registered property refuses an initial value in container units (`cqw`), as in Chrome.
- The `inset()` that `xywh()` and `rect()` compute to has its percentages as they were written: `20%`, and not `20.000002%`.
- A container query on an `attr()` whose attributes hold each other no longer ends the process.
- **The CSS Custom Highlight API**: `CSS.highlights` and `Highlight`, with `highlightsFromPoint()`; `::highlight()` in
  `getComputedStyle`; and what it paints — a background, a colour, a decoration, a shadow — in a screenshot.
- An `Animation` of a page that has gone, held by a window it opened, no longer acts on an animation of the next page, and
  reads as one that is idle; an animation of the initial `about:blank` of a frame or a pop-up no longer takes the events of
  its page's animations; one of a frame that was removed or navigated no longer runs on: a CSS animation or
  transition is canceled, a script's has no current time, and `commitStyles()` throws an `InvalidStateError`.
- `getComputedStyle` has the `width` and `height` an `<rt>` or an `<rb>` declares, and the insets of a relatively positioned inline
  element in pixels where they are percentages.
- The rules a constructed style sheet had are out of it (`parentStyleSheet` null) as soon as `replaceSync()` returns.
- `getTiming().easing` of a CSS transition is its `transition-timing-function`, `ease` by default, and its keyframes are `linear`:
  they were the other way round.
- A transition whose element is removed, hidden or changed as it ends — in its `transitionend` listener, a `finish` one, a reaction
  of `finished` or an animation frame callback of that frame — fires `cancel` at its `Animation`.
- A transition that takes the place of a canceled one has its `transitionrun` and `transitionstart` after the `cancel`, however soon
  it is over itself.
- `updatePlaybackRate()` on a running animation of a frame that is gone leaves it `pending`, with the rate it had.
- A transition changed while its timing function has it past its property's range starts from the value shown: an `opacity` of 1, not
  of 1.6.
- A transition whose `effect` a script set to null takes its whole duration when it is reversed, and it, as a CSS animation, has its
  `transitionend` or `animationend` in the next frame.
- `document.timeline.currentTime` begins at 0 on the blank page of a session that was reset.
- **`:has()` with a sibling in its argument is matched again** as an element that argument tells by its tag, a class or an attribute
  alone is inserted or removed: `:has(div + .a)` was not, for the `<div>`.
- `:in-range` works in a style sheet: a rule with it was dropped.
- `:playing` and `:paused`, in a style sheet and in `matches()`, and `:picture-in-picture`, which nothing is.
- `:lang()` after `::part()`, and `::highlight(*)`, which styles every highlight.
- A `style()` container query is asked again as an attribute, the font or the writing mode it reads changes.
- `attr(DATA-X)` finds the attribute in any case on an HTML element.
- `FontFace` has `width`, and a `@font-face` its `font-width`, beside `stretch` and `font-stretch`; and `font-family: "Arial"`
  reads back as `Arial`, as in Chrome and Firefox.
- **`:muted`, `:seeking` and `:buffering`** match a `<video>` or an `<audio>` by its state (`:stalled` and `:volume-locked` are known, and
  match none).
- `font-variant-emoji` is a property, and `font` and `font-variant` reset it.
- A shadow root keeps its `adoptedStyleSheets` as its host is moved into a `<template>`'s contents and out of them.
- A `<base>` inserted, moved or changed, and a `history.pushState()`, no longer change what the `url()`s of the styles there already are
  of, and what is parsed after goes by the new base.
- A `style` attribute set to the text it has is not held to a `Content-Security-Policy` the page has taken since.
- `overflow-clip-margin` on an `<svg>` is heeded.
- An animation run in reverse holds a `steps()` keyframe on the side of the jump a browser does.
- A pressed link is `rgb(238, 0, 0)`, as in Chrome and Firefox, and a `<body>`'s `link` and `alink` colour its links.
- In the CSS Typed OM, the computed value of a logical corner radius (`border-start-start-radius`) is a `CSSUnitValue`.
- An animation's `getComputedTiming()` has a `startTime`.
- `min-width: auto` and `min-height: auto` are `auto` to `getComputedStyle` for a flex or grid item and a box with an `aspect-ratio`,
  and a text field's `line-height` is no less than its normal one.
- **`overflow: clip` stays beside an axis that scrolls** (`overflow: auto clip`), where it became `hidden` and scrolled.
- Rules of `::target-text`, `::search-text`, `::spelling-error`, `::grammar-error`, `::cue`, `:past` and `:future` are parsed, and no
  longer drop the other selectors of their list; `text-justify` applies to a `::first-line` and a `::first-letter`; `steps(calc(…))`
  computes its count; and `outline` is written as its width, style and colour.
- A container unit (`cqw`) in an SVG length is of its container.
- A legend with a ruby `display` has the width of its box.
- `attr(var(--name))`: an `attr()` takes its name and type from another function, or in braces, as in Firefox.
- `getComputedStyle(element).textDecoration` resolves a colour made of `currentcolor`, as `textDecorationColor` does.
- An attribute that only the fallback of an `attr()` or a `var()` names has its own `var()` and `attr()` replaced there.
- A cycle of attributes that `attr()`s and `var()`s name one another by is invalid as a whole, whatever order they name them in, and so is
  a `font-size` or `line-height` that an attribute takes back to itself through a registered property in `em` or `lh`.
- `::details-content::before` and the like, `::before::marker` and `::cue(b)` are selectors: `querySelector()` threw at them, and a rule of
  `::cue(b)` was dropped.
- An `attr(class)`, `attr(id)` or `attr(style)` follows the element as its classes, its `id` or its style changes, in the `content` of a
  pseudo-element too: it kept the value it was first drawn with.
- `CSS.supports('selector(::-webkit-foo)')` is false of a pseudo-element the driver does not know, which a style sheet takes all the same, and
  `::-webkit-input-placeholder` styles the placeholder.
- `getPropertyValue('all')` is the CSS-wide keyword its longhands were each set to, where it was empty.
- `&` outside a style rule is `:scope`: `querySelector('& > b')` and `matches('&')` threw a SyntaxError.
- An attribute that only the fallback of a reference closing a cycle leads back to, through a custom property, keeps its value.
- **A dialog or a popover fades out** where its `display` and `overlay` transition with `allow-discrete`: it stays over the page until they
  end, inert, and an element, no `::before` or `::after`, whose `display` transitions to `none` is shown until then. They went at once.
  `overlay` is a property.
- A declaration block's text has `all: inherit` where each of its properties was set to `inherit`, or another CSS-wide keyword, by itself.
- `flow-start` and `flow-end` align, and are what `getComputedStyle` has for `flex-start` and `flex-end`, as in Chrome.
- `touch-action` takes `pan-left`, `pan-right`, `pan-up` and `pan-down`.
- A `color-mix()` or a relative colour of `currentcolor` animates in Oklab.
- A transition whose last frame falls on its end, but for a rounding error, ends in that frame, not the next.

### Canvas

- A text's glyphs are each drawn over the ones before, which shows where they are translucent; `letterSpacing` keeps a bidi
  override's order; and a `font` of `0px`, or of a `calc()` size, is taken.
- A shape with a shadow under `source-in`, `source-out`, `destination-in` or `destination-atop` is composited after its shadow, by
  what that leaves of the canvas.
- A `fillRect` of no area under an operator that applies to the whole canvas (`copy`, `source-in`, …) clears it, and what is drawn
  under a transform that flattens it does nothing.
- `filter: blur()` takes in the ink of a text just off the canvas.
- A `filter` naming a `<filter>` draws what that brings onto the canvas from off it.
- A text's overlapping glyphs cast one shadow under any operator but `source-over`.
- A `font` and a `letterSpacing` take the viewport's and a query container's units (`5vw`, `10cqw`).
- `createImageBitmap()` resizes smoothly, as `resizeQuality` says: it took the nearest pixel, `pixelated` or not. It takes
  `imageOrientation: 'none'`, the old name of `from-image`.
- A canvas or SVG line with `round` joins is rounded on the outer side of each turn alone, no longer over its inner side and past its ends.
- A curve stroked with a line wider than it is round has no spill at its center, and a hole there only where it turns by more than half
  a circle, as in Chrome and Firefox. A path scaled past any number (`Number.MAX_VALUE`) still has points in it.
- A curve drawn with a wide line is round, and as wide as its line: it was drawn as its few straight pieces.
- A dash of no length (`setLineDash([0, 8])`) is a dot where the line's caps are round or square. It was not drawn.
- `measureText()` gives `0`, not `-0`, for text with nothing below the baseline.
- A canvas drawn on through a `<filter>` with a `currentcolor` in it is tainted, as in Chrome and Firefox.
- `getContextAttributes()` has `toneMapping`.

### Input

- **`offsetX` and `offsetY` of a click or any mouse event are whole numbers**, as in Chrome and Firefox, where the target lies at a
  fraction of a pixel, and so are its `pageX`, `pageY` and an `<input type="image">`'s coordinates. They are in the element's own
  space, its transforms undone, and go on being so after the event.
- `movementX` and `movementY` of a `pointermove` and a `mousemove`; both were 0.
- `<input type="color">` has the `colorspace` attribute, as HTML and Firefox have it: the value is a `color(display-p3 …)` in the
  Display P3 space, which Chrome 159 has not. `HTMLInputElement` has no `alpha`, as neither browser has one.
- `navigator.clipboard.write()` refuses more than one item, a Blob of another type than it is given for, and a PNG that is none with a
  `DataError`, and a string for one with a `NotAllowedError`. The Blob of a `web` format has its type with the prefix, and
  `ClipboardItem.supports()` takes no type with parameters or capitals.
- **The pointer follows what is under it**: an element hidden, moved, covered, animated, removed or scrolled away under the pointer
  gives its `:hover` up, and the boundary events (`mouseout`, `mouseover`, …) come, with no move of the test's, as the page's next
  frame begins. A page at rest has one, as in Chrome, for a removal, a move of the focus (`showModal()` too), a fragment navigation, a
  frame's load or an animation, and for no other change. A click's press and release are at what is there when each comes: a
  `mousedown` listener that hides its element has the `mouseup` go to what was under it.
- **A window that loses the system focus** — to a pop-up a click opened, as it closes — has its focused element's `change`, `blur`
  and `focusout` before its own `blur`, `:focus` matches nothing in it, and the element's `focus` and `focusin` come as it is back.
- **Selected text can be dragged**: `drag_to` from it begins a drag of the selection, as in Chrome and Firefox, and dropped in a text
  control or an editing host it moves there, with `beforeinput` and `input` of `deleteByDrag` and `insertFromDrop` — or is copied, from
  another document or from a page's plain text. What a script's `dragstart` listener put in the drag's data is inserted likewise.
- A closing window's `blur` listener that calls `focus()` no longer brings the focus back to it.
- **A box that scrolls takes the focus without a `tabindex`**: by `focus()`, by `autofocus`, as a dialog opens, and by Tab where
  nothing in it does — its keys scroll it then — but not by a click.
- A click in a frame that is scrolled out of view brings the frame into view in the page round it.
- Enter in a text field submits a form with a date or a time field beside it, as in Chrome and Firefox.
- A `<select>` with nothing selected shows its first option as that is no longer `disabled`, or as the list box becomes a drop-down.
- Setting an option's `selected` to what it is does nothing: `false` selected the first option of a `<select>` with none selected.
- The `<selectedcontent>` of a `multiple` `<select>` has a copy of every option, those not selected hidden, and any other's is
  copied without the scripts and frames of its option. An `<option>` a page writes in one is no option of the select.
- Setting the selection to what it is fires no `selectionchange`.
- The coalesced events of a `pointermove` have the target the listener sees, none of a shadow tree's inside.
- Text put on the clipboard as a `Blob` is read as UTF-8, its byte order mark left out.
- **Tab follows `reading-flow` and `reading-order`**: through a flex or grid container in the order its items are shown in, or in the
  one the page gives them.
- Tab from an element that is no stop itself goes on from there in a page where a `tabindex` above 0 reorders the stops.
- Tab goes on into the popover a click showed where the click left its button inert, disabled, hidden or with `tabindex="-1"`.
- **A scroll container that snaps as it is laid out fires `scroll` and `scrollend`** — as the page loads, as its slides are inserted or
  shown, as one of them grows — whether or not a script asks where it is; and an adjustment of scroll anchoring fires `scrollend`.
  Either, in a closed `<details>` or in another box whose contents are skipped, does as it is shown, or read by a script.
  Nothing moves it before that: its content emptied and filled again meanwhile, it is where it was.
- **A scroller left past its end as its content shrinks fires `scroll` and `scrollend`** as it is moved back, the page and a
  `<textarea>` too, whether or not a script asks where it is; one that was empty for a frame starts from 0 as it is filled again, and
  so does a page whose root was `display: none`. The adjustment of scroll anchoring does not wait for a script to read the page
  either, and one undone in the same frame fires nothing.
- **The `scrollend` of one scroller comes before the `scroll` of the next** scrolled in the same frame.
- A scroller in a closed `<details>`, or in other skipped contents, is adjusted as it is shown by what was last seen of it, however
  much was changed, removed or hidden meanwhile.
- A scroller moved back to the end of content that shrank keeps in place what it shows there as the content changes again, and one whose
  content runs the other way from now on is at its start.
- **A range is slid by the pointer**: a click on the track of an `<input type=range>` brings its thumb there, and `drag_to` from it takes
  the thumb along, with an `input` for each value and a `change` at the release. A click on the thumb leaves it where it is. A thumb the
  page draws (`::-webkit-slider-thumb` of `appearance: none`) is as wide as its style has it.
- A range's value has no more than 15 digits, unless it is a whole number, and an exponent from 1e18: `0.333333333333333`, `5e+20`.
- An input a listener of the press has made another control of, by its `type`, is not clicked, nor is what it is in.
- A rule for a control's part in a state (`::-webkit-slider-thumb:hover`, `::file-selector-button:hover`) no longer takes the other
  selectors of its list with it, and `::details-content:hover` matches.
- **Enter in a field fires its `change`** where it submits no form too: in no form at all, or in one with several fields and no button.
  Whether it submits, and by which button, is what the `change` listeners leave: a button one of them enables is clicked.
- Enter with Control, Alt or Meta held submits as Enter alone does, and clicks the button in focus.
- `pointerrawupdate`, before each `pointermove` of an `https:` or a `localhost` page.
- An element made by the parser, or by `innerHTML`, in a shadow root with a custom element registry of its own is that registry's, and a
  constructor or a reaction run by the parser can't `document.write()` or `open()` in any document it is of.
- A `<slot>` hears `slotchange` as `assign()` gives it a node that is not its host's child.
- **A click lands on an SVG shape's stroke where it is drawn**: its dashes and not the gaps between them, its caps and mitered corners, a
  `non-scaling-stroke` by its width on the page; `isPointInStroke()` answers the same. A line's fill takes a click at its
  points alone.
- An SVG shape with a `pathLength` of 0 has no dashes, one of no size no `getBBox()` nor points along it, and the moves of a path that
  nothing is drawn from are not in its box. A text of `text-rendering: geometricPrecision` measures the same at any zoom.
- **Tab selects the text of the `<input>` it goes to**, as it does in browsers, so what is typed next replaces it: it was typed at the
  text's end. Into a `<textarea>` it is typed at the start, or where the caret was.
- **An access key works**: `send_keys([:alt, :shift, 'k'])` focuses and clicks the element with `accesskey="k"`, and picks an option.
- The arrow keys go by the lines of a vertical text (`writing-mode`): up and down along them, left and right from one to another.
- A selection that ends with a block that has a height and no text, an image's or an `<hr>`'s, ends in a line feed, as a string.
- A line joined to a `<style>` or a `<script>` that is shown puts no `<span>` in it.
- What is selected in a number field goes as a character no number has is typed over it (`send_keys 'x'`), and a text pasted there
  leaves out what is no number's (`1,234` is 1234), as in Chrome.
- A page's selection is empty once its range has been moved into another document, and stays so when it is moved back.
- **A `focus` or a `blur` in a shadow tree is heard by listeners on its host**, and so is any composed event that does not bubble.
- `set('1,234')` on a number field gives `1234`, as typing it does; it gave an empty field.
- `a<div style="user-select: none"></div>b` selected is `ab`, with no line feed.
- An element that leaves the page loses its pointer capture, though it is put back at once.
- A click on the summary a browser makes for a `<details>` without one opens it, and a floated or inline-block `<details>` is as wide
  as that summary.
- The wheel over a `::before` or `::after` that scrolls scrolls it, and its element hears the `scroll`.
- The line feed that ends a text in an editing host stays as the text before it is typed over.
- `execCommand('outdent')` leaves the part of a `<blockquote>` that stays its attributes and the elements its lines are in, and takes
  the `<br>` that ends a line out with it; an alignment leaves a `<center>` in place.
- A click on an image with a `usemap` is the click of the `<area>` under it: the link of a shape is followed, and hears the events.
- `execCommand` leaves the white space between the blocks it wraps, renames or indents, and round the items of a list, where it is
  written, and `outdent` keeps a `<br>` that ends the last line, as in Chrome and Firefox.
- Backspace at the start of a line leaves the non-editable element that ends the line before (a mention, a tag) and joins the two
  lines beside it; it deleted the element too. Delete before a block that starts with one does likewise.
- A `clip-path` of an SVG text takes a click away between characters that are placed apart.
- `insertOrderedList`, `insertUnorderedList` and `outdent` leave a sublist in the `<li>` that holds it, where it was moved out to be
  its sibling. `indent` with the caret in an item of several lines indents the item in its list, not the list in a `<blockquote>`.
  An item taken out of a list keeps its `<br>` before the rest of the list, and `queryCommandIndeterm` is false for an item and its sublist.
- `insertOrderedList` and `insertUnorderedList` in a list that holds no item (`<ul><p>`) make it one of the other kind.
- `insertUnorderedList` and `outdent` keep the comments beside the items they take out in the list that stands, and drop them where none does;
  a selection of a comment alone changes nothing. A comment beside what they make a list of stays outside it.
  The selection stays on the items it was on, one that ended right after the list too, and a comment before a `<br>` makes no empty item.
- Backspace or Delete over a selection that holds nothing collapses it, so that the next one deletes: it did nothing, however often.
- **Backspace at the start of a line that is alone in a quotation or a nested list takes it out of that first**, and joins it to the line
  before when pressed again, as in Firefox.
- **Enter in a `<blockquote>`, a `<section>` or another such block with bare text makes paragraphs in it**, where it broke the block in two;
  in a `<form>` it puts a `<br>`; and at the end of a line that ends in a link the new line has none of the elements round that link.
- Shift + Enter at a link's edge breaks the line in the link, and what is typed next is out of it. One over a whole `<b>` stays in it.
- Deleting the last of a bold line in a `contenteditable="plaintext-only"` host leaves its `<b>`, so that what is typed there later is bold.
- The arrow keys and Control + Backspace stop at a table cell's edge, where they went past the first character of the next cell, or did
  nothing; and Backspace takes back the empty line Enter made at the start of a cell.
- The arrow keys pass over what is not editable in a non-editable block or table cell of an editing host, where they went into it and
  what was typed next was lost; they go into an editing host in such a block and out of it again, the focus with the caret, as in Chrome.
- A deletion across table cells leaves a non-editable one as it is; and a space beside an `inline-block` or an inline table that holds
  blocks is one the arrow keys stop at, and Backspace and Delete delete.
- Enter in a list item of several paragraphs leaves a line to type on in each part; bold taken off a line keeps the `<br>` that ends it; and
  a command over a selection that ends after a mention leaves that selected.
- A Backspace or a Delete that deletes nothing fires `beforeinput` alone, with no `input`.
- `insertOrderedList` and `insertUnorderedList` make an item of each line of a `<p>` or a `<div>` broken by `<br>`s, and their state is
  false for a selection that ends at the start of the block after the list.
- `execCommand` does nothing, and returns false, where the selection ends in a `contenteditable="false"` element.
- `execCommand('cut')` with nothing selected in a text control or an editing host returns true.
- `execCommand('createLink')` over all the text of a link gives that link the address; with `styleWithCSS`, a style joins the `<span>` beside
  it that has it; `formatBlock` leaves the comments before a line out of the block; and typing over a selection of several blocks keeps
  the styles of the text it joins.

### Navigation

- Each download a script or a click begins is requested, though a link, a form or another download follows in the same task.
- A form submitted or a link followed after `history.back()` has its `navigate` event and its `beforeunload`, as the traversal has.
- A page that reloads itself on every load no longer ends a visit in a `SystemStackError`.
- An `<iframe>` and an `XMLHttpRequest` send the Referer of when they were inserted or sent, whatever referrer policy the script
  sets next.
- A form sends the Referer of when the task that submitted it ended, whatever referrer policy a later one sets.
- Each link followed in one task asks the page's `beforeunload`, though the next replaces it — before the document of a frame or
  a new window that a link before it went to is made.
- A `javascript:` URL a frame navigates itself to as it loads runs ahead of its `load`, which a string result never fires; and of
  frames inserted together, those of a `javascript:` URL come first, then those of a `srcdoc`.
- **A frame a link, a form or a script navigates holds nothing up while its server works**: the page's timers and its other frames'
  navigations go on, and each frame loads when its own server has answered.
- A navigation the user declines in the `beforeunload` dialog, or a `navigate` listener cancels, leaves the one under way to go on,
  whose response is awaited too — a declined link the link or the `location` before it, though begun in the same task.
- A link, a form or a `location` begun while the server works on a page's navigation is requested at once, and what a script
  navigates a frame to in the task that leaves the page is requested too.
- A page's form submitted after a link into a new window or a frame asks `beforeunload` before the document of that one is made.
- A form into a new `noopener` window sends the Referer of when the task that submitted it ended.
- **A link clicked is requested at once**: up to 100 ms of the page's timers ran first, so one that navigated elsewhere meanwhile had
  the link never requested, and a poller ran a tenth of a second more than in a browser.
- **So is a navigation a timer begins** — a `location`, a link, a form, a reload: the rest of a 100 ms step of the page's timers ran
  first, in every window of the session. What is left of a test's `sleep` passes on the page it leads to.
- **A find that fails right after a click or Enter whose form was not submitted, a field being invalid, says so** in a second line of
  its message: the field and its validation message.
- A `<style>` moved into a frame with an `@import` under way fires one `load`, not two.
- **A page is not rendered while its head's style sheets and scripts block it**: no `requestAnimationFrame` callback runs, and no
  observer is told, until what blocks it is in — with `blocking=render` and `<link rel=expect>` too.
- **`first-paint` and `first-contentful-paint` are there** for a page that asks for them (`performance.getEntriesByType('paint')`, a
  `PerformanceObserver`).
- An `<iframe>` moved from a frame into the page, and navigated by the frame's own script, holds the `load` of the page it is in.
- An import map that comes later changes nothing a module resolved already.
- A `javascript:` link followed in the task a form with a `javascript:` action is submitted in runs its script too, and a policy is
  asked of a `javascript:` URL as its script is to run.
- A module whose fetch failed is asked for again by the next `import()` or `<script type=module>` of it.
- An event of a node in a document that is gone — a removed frame's — runs no listener.
- A form control the parser gave a form stays that form's until the two are parted, and an `<img>` has one too (`form.logo`).
- A form-associated custom element is told (`formDisabledCallback`) as a move, or another `<legend>`, takes it out of a disabled
  `<fieldset>`; and one the parser makes has its attributes written over those its constructor set.
- `XMLSerializer`, and the `innerHTML` of an XML document, keep an `xmlns` that says again what its parent's does, and write no
  prefix an element has given another namespace.
- A script of `createContextualFragment()` runs as soon as it is in, holding back none beside it.
- A JSON page is read as UTF-8 whatever its `Content-Type` says.
- **A window of another origin has its named frames** (`popup.frameName`), and a page's own functions called on it or on its `location`
  (`getSelection.call(popup)`, the getters `Object.getOwnPropertyDescriptor()` finds) throw a SecurityError, where some read what it
  holds. What its `postMessage()` refuses is refused with the page's own errors, and once its frame is removed it has none of its
  frames. An object made with a window as its prototype keeps what is written to it, which went to the window.
- `document.open(url, name, features)` opens a window, as `window.open` does.
- An error in an inline `<script type="module">` names its line of the page, not of the script.
- Of two refreshes (`<meta http-equiv=refresh>`, `Refresh`) due together the later one is followed, and a navigation, a form or `stop()`
  ends one that is waiting.
- A page keeps its place by the text in view as what is above it changes (`overflow-anchor`), where it went by elements alone.
- A frame that a Trusted Types policy removes runs no `javascript:` URL.
- A custom element's `connectedCallback` has its microtasks run before the page goes on to what follows the element, and a mutation
  observer and a promise run before the `<script>` they were queued ahead of.
- A `<video>` or an `<audio>` picks what to load once the microtasks of the script that set it have run, as in Chrome and Firefox.
- **The `Origin` interface**: `Origin.from()` of a URL, a link, a message or a window, compared with `isSameOrigin()` and
  `isSameSite()`.
- `performance.getEntriesByType('visibility-state')`, and an observer of it, tell when the page was hidden.
- **A page has the focus again** once the `rel=noopener` window that took it is closed, and after a session's reset, a Tab out of the last
  page before it too: `document.hasFocus()` was false in every page after it, and no `focus` or `blur` fired.
- `frame.contentWindow.__proto__ = …` throws, and no longer changes a prototype.

### Markup

- **`<template for=name>` patches the page**: what it holds goes where the page has a `<?marker name=…?>`, or in place of what is
  between a `<?start name=…?>` and its `<?end?>`, in a page as it loads, in `document.write` and in `innerHTML`, as in Chrome.
- **`<?target data?>` in HTML is a processing instruction**, as in Chrome, where it was a comment — a `<?php … ?>` left in a page too,
  but not `<?xml … ?>`. It has `getAttribute()` and `setAttribute()`, and a sanitizer's `processingInstructions` tells which stay.
- `innerHTML` writes a processing instruction with its `?>`, and its `setAttribute()` refuses a name or a value XML has none of.
- A custom element or a frame the parser puts into an element a script has taken out of the page is not connected, and loads nothing.
- XPath's `id()` searches the document of a node that is in none, and the results of an attribute of no element take other nodes.
- `Range` and `StaticRange` inherit `NodeRange`, which has their containers.
- `getIntersectionList()`, `getEnclosureList()`, `checkIntersection()` and `checkEnclosure()` of an `<svg>`.
- A `<script>` whose `type` is `module`, `importmap` or `speculationrules` with white space round it does not run.
- `:open` matches a select no more once it is a list box.
- A hidden row of a table, or a group of them, that a page's own style displays is visible, where it was collapsed.
- A custom element that a script inserted with it takes out has its `connectedCallback` called before its `disconnectedCallback`.
- `textLength` of an SVG text is 0 once the attribute is taken away or is no length, as in Chrome and Firefox, and a negative length
  given an `SVGLength` by `valueAsString` is its initial value.
- `Range.toString()` has the text before the range's end in an element that has the end and not the start: `xb` of
  `x<p>b|</p>`, which gave `x`.
- `Range.insertNode()` ends a collapsed range by where the node went once the scripts in it have run, and is an `IndexSizeError` where they
  took that much out of the parent, as in Chrome and Firefox.
- **A media element has `srcObject`**, null, which set to null loads the element anew. A page that lets go of a player by it made a property
  of its own.
- The `<a>` of an SVG has the parts of its URL (`hash`, `pathname`, `host`, …).

### Content Security Policy

- **Trusted Types are enforced**: a page whose policy has `require-trusted-types-for 'script'` or `trusted-types` is held to it at
  `innerHTML`, a script's `src` and text, `setAttribute` of an event handler, `eval`, `setTimeout` of a string, `document.write`, a
  worker's URL and the other injection sinks, through `trustedTypes.createPolicy` and the `default` policy; what a page breaks of
  it is reported as any violation is. An app that turns it on had its tests pass on what browsers refuse.
- What a policy violation quotes of a script keeps a character of two halves whole.
- The violation report of a `<style>` has its line, and a handler in a `<template>` makes none.

### Network

- **A wait is as long as it was given while a WebSocket, an `EventSource` or a long poll is open**, a worker's too: `has_css?`,
  `find` and the rest gave up after 0.1 to 3 s where the page was silent meanwhile, and a broadcast that came later was missed.
  One that is to fail takes its whole time on such a page, as in a browser; a page with nothing open still answers at once. So
  does a wait go on while the page polls its server on a timer.
- In such a wait the page's clock goes no more than a second ahead of the real one: Action Cable's client took its connection for
  dead, and reconnected, several times in a wait of 3 s, missing what was broadcast in between.
- A `WebSocket` the app answers with a 404, or any response but the upgrade, fires `error` and `close`; it stayed connecting.
- A page's `fetch()` may be a long poll (`rack.hijack`), as an `XMLHttpRequest` may; the app was offered nothing to take. A long poll is
  closed as its page is left or its frame removed. A `rack.hijack` response header is called with the connection, whose body was empty.
- **A `SharedWorker` fires `error` when its script does not parse or throws as it runs**, where nothing told the page; and the `error` of a
  `Worker` whose classic script does not parse is a plain event, as a module's is.
- What a module imports is requested under the `Referrer-Policy` of the module's own response, and so is what a cross-origin style
  sheet asks for.
- **A script, a module or a style sheet a service worker answers with a response it was redirected to loads**
  (`respondWith(fetch(…))` of a URL that redirects); it fired `error`.
- A worker whose `data:` URL is none fires `error`, and a module worker of an empty `blob:` no longer does.
- **An `XMLHttpRequest` tells of its response as it comes**, part by part as an app that sleeps between them sends it — `progress`, and
  `responseText` so far — as `fetch()` does; a service worker's streamed answer too. One aborted in the middle has the entry of what
  had come in the Resource Timing timeline.
- Two `<link rel=prefetch>`s of one URL are one request and one timing entry while it is under way.
- `window.stop()` ends a body a service worker is streaming, and a frame removed or navigated what it was fetching: a promise the page
  waited on stayed pending.
- A response in `charset=utf-16` is read in it by an `XMLHttpRequest`, whatever is in it: ASCII text had a NUL after each letter.
- The `type` of an `XMLHttpRequest`'s blob has the parameters of the type `overrideMimeType()` gave.
- A module's Resource Timing entry is there as soon as the module is, not once all it imports is.
- `renderBlockingStatus` of a Resource Timing entry says whether the page waited for it to be rendered.
- A `keepalive` request's bytes count against the quota until the page's event loop takes its answer: two begun in one script are
  refused or not whatever the app's speed.
- A frame a timer navigates loads as much later on the page's clock as its server took, as one a script navigates does.
- A script or a style sheet a service worker is busy with loads as much later on the page's clock, as an image does.
- A worker's message comes after what the page was to run before it — its timers, a message of its own — however long the page's
  scripts ran meanwhile: a page busy for 80 ms after setting a zero timer, or one of 100 ms, took a message sent at 30 or 150 first.
- **A redirected script's `import('./x.js')` resolves against where the redirect led**, which is the import's `Referer` too, and one of a
  script of another origin, loaded without CORS, resolves no relative URL. They went by the script's `src`.
- **A worker's script served with no `Content-Type`, or with one that is not JavaScript's, is refused**, a classic worker's and a
  `SharedWorker`'s too: the worker fires `error` and does not run, as the specification says and Firefox does, where Chrome runs a
  classic one: serve it as `text/javascript`. A module worker's of a `blob:` or `data:` URL is held to its type too.
- A worker's scripts are UTF-8 whatever their charset or byte-order mark says; and the modules a worker's module imports are requested under
  its `Referrer-Policy`.
- A request let go of before its response — by `window.stop()`, or an image given another `src` — has its Resource Timing entry.
- So has a style sheet's import, a CSS image, and an image a service worker was asked for.
- **A `<video poster>` loads as an image does**, and the document an SVG `<use>` references beside the page: the page's timers run while
  the app works on them, and the `load` of a page that has one waits for it. A poster is one request with an `<img>` or a CSS image of
  its URL, and a `<use>` fires `load` and `error`, as in Chrome.
- **A `<link rel=prefetch>` loads beside the page** as well, its `load` or `error` and its Resource Timing entry coming with the
  response, and no longer holds the page's `load`. A preload of an image or a `fetch` answered with an error status fires `load`.
- **The `Link` headers of a page's response are followed**: what one names with `rel=preload` — Rails sends one for each
  `stylesheet_link_tag` and `javascript_include_tag` — `prefetch` or `modulepreload` is requested once, whether the page
  names it or not, and used by what asks for it.
- **`fetch()` sends what a browser does**: a non-ASCII header value as its bytes, `Sec-Fetch-*` in a CORS preflight, a request again
  that a server answered with 421, and not one whose body is a stream when a redirect or a 401 would need it a second time.
- A response cut short of its `Content-Length` gives its body's first part and then fails, a header with a NUL in it is a network error
  in `no-cors` mode too, and a page that defines `Object.prototype.then` reads bodies as any other.
- `fetch` is a member of `WorkerGlobalScope.prototype` in a worker, where a script that wraps it looks for it.
- A response of any status is cached for as long as its `Cache-Control` or `Expires` says, and what a `POST` redirects to is requested
  again however fresh the cache's copy is. `Pragma: no-cache` beside an `immutable` is ignored.
- A `<link rel=preload>` with a `type` its `as` does not have is not fetched, one with an `imagesrcset` fetches the source that
  selects, with no `href` too, and a change of its `type` does not fetch it again.
- **An image, an audio or a video opened as a page, or in a frame, is shown in one**, where its bytes were shown as text.
- **A page the server gave an `ETag` or a `Last-Modified` is asked for again with it**, and a `304` shows the stored page.
- A `javascript:` URL that navigates another frame runs only if that frame's `Content-Security-Policy` allows it too, a form that
  posts to another frame takes its own page's policy there, and a `blob:` page gone back to has the policy it was made with still.
- A `<script>` with two attributes of one name has no nonce, and the `nonce` attribute emptied as an element is inserted is told to
  a `MutationObserver` and to `attributeChangedCallback`.
- **`fetch()` answers as the response's head comes, and its body is read part by part** as an app that sleeps between them sends
  it, by the page's clock: a reply streamed as it is written shows as it does in a browser. The page waited for the last of it.
- A loop of `await`ed `setTimeout(…, 0)`s waits 4 ms between runs past the fifth, as a chain of them does: a page that polled so
  for something that never came ran out of memory with its clock all but still.
- **A service worker reads the `blob:` URLs its page makes**: fetching one it was sent was a network error.
- A navigation preload that is a redirect is followed when the service worker answers with it, by the `Referrer-Policy` it came
  with; registering a script behind a redirect is a `SecurityError`; and `waitUntil()` called once its event is over throws.
- A navigation sends `Upgrade-Insecure-Requests: 1`, and an `integrity` whose digest is not base64 checks nothing.
- Setting the `src` of a frame of another origin to its own URL with a fragment keeps its document, and the `<iframe>` hears `load`.
- **A `<link rel=preload>` loads beside the page**: its server's time passed inside the append. A script, a style sheet, a font, an
  image, a `fetch()` or an `XMLHttpRequest` that asks for it meanwhile waits for it, one request made, though its response says
  `no-store` — two links of one URL make one too. (One a service worker answers itself still has its time pass inside the append.)
- A `<link>` moved into a frame, or changed there by the page's script, as its style sheet loads styles the frame, and has the one
  `load`. What its sheet `@import`s is applied in whichever document it is moved to.
- An SVG `<use>` in an `about:srcdoc` or `about:blank` frame fetches the document it references.
- A `<feImage>` fires no `load` or `error`, an image given to an `<audio>` is an `error`, and a style sheet whose link is removed
  as it loads has its Resource Timing entry.
- The Resource Timing entry of a video's, an audio's or a text track's file ends when its response does.
- **An `https:` page's requests to an `http:` host are mixed content**, as in Chrome and Firefox: an image, an audio or a video is
  asked for over `https:`, and a script, a style sheet, a frame's document, a `fetch()` or an image of a `srcset` is refused — or
  asked for over `https:` too where the page's policy has `upgrade-insecure-requests`. Hosts of this machine (`localhost`,
  `127.0.0.1`) are not affected, nor are the page's own navigations.
- **`upgrade-insecure-requests` works on an `http:` page** too: what it asks for, its forms and its links to its own origin go over
  `https:`, but to a host of this machine, the default host `www.example.com` among them.
- A service worker is offered an upgraded request, by its `https:` URL, and `WindowClient.navigate()` takes a frame of a
  `localhost` page to an `http:` host.
- A `__Host-` cookie needs a `Path=/` of its own: one set with no `Path` is refused, as in a browser.
- Web Crypto takes the key formats `raw-secret` and `raw-public`, and the usages `encapsulateKey`, `encapsulateBits`,
  `decapsulateKey` and `decapsulateBits`.
- `cache.addAll()` refuses two requests one response would answer by the first one's `Vary` alone.
- An upload's events are fired where the page has got `xhr.upload` by the end of the request's `loadstart`, and not for a listener
  added later where it has not.
- A `<link>`'s `blob:` URL can be revoked as soon as the link is in the page, and a preload whose `imagesrcset` names no image asks for
  nothing.
- A service worker's static route that races the network and the worker takes the network's 404 or redirect where the worker answers
  nothing, and asks for it once.
- **An interim response is in the timeline**: a Rack app that sends one (`rack.early_hints`, Rails' `send_early_hints`) has its
  time as the entry's `firstInterimResponseStart` and `responseStart`.
- `<link rel=modulepreload as=text>` fires `error`, as in Chrome and Firefox.
- `moveBefore()` of a `<link>` keeps its style sheet, with no request.
- A CORS preflight's answer is kept for its `Access-Control-Max-Age` by the page's clock: a page that waits past it asks again.
- A page whose `Content-Language` names several languages is in the first of them, as in Chrome and Firefox.
- An `import` with an attribute other than `type` is a `SyntaxError`.
- The upload listeners of an XMLHttpRequest with no body, or of a synchronous one, make no CORS preflight.
- The promise of a service worker's `skipWaiting()` is resolved once its `activate` event has been dispatched.
- `new Request(request, {body})` leaves the body of `request` unread.
- `referrerPolicy` of an SVG `<image>` and `<script>`.
- A request a service worker's router rules were asked about tells in its timing what they made of it: `workerMatchedSourceType`,
  `workerFinalSourceType`, `workerRouterEvaluationStart` and `workerCacheLookupStart`, and no `workerStart` where it ran no fetch event.
- The progress events of an XMLHttpRequest compute no total of a compressed response, as in Chrome.
- `clients.matchAll()` gives a service worker the windows by when they last had the focus, and the workers last.
- **A `fetch()` or an asynchronous XMLHttpRequest of a body its app writes for good is answered**: the body is cut at a minute of its
  app's sleeps, 4,000,000 writes or 256 MiB, which a warning tells of, the app's next write raises `Errno::EPIPE`, as a server's does of a
  closed connection, and the body is closed. The page has what came, as late as it was written, and the stream stays open until it aborts
  or cancels it. The page waited for ever for the last of one. A body that ends before that is read whole, as it was.
- A BYOB reader of a body whose app slept as it wrote it comes to its end, where it waited for good.

### Images

- An image a page has loaded from a `blob:` URL is shown again by an `<img>` of that URL after `URL.revokeObjectURL()`.
- **A resized window, or frame, selects the images of `srcset`, `sizes` and `<picture>` again**, as a mobile layout tested with
  `resize_to` needs: an image kept the source its page was loaded with. One whose `sizes` is `auto` follows its own width. While
  it is hidden it keeps the source of the width it was last shown at.
- **A CSS background and an `<img>` of one URL are one request**, and a cacheable image a page and its frames ask for at once is
  one request to the app. An image another document of the page's origin has loaded, the page before it too, is `complete` at once
  where it is cacheable, and a copy of a loaded image in a document that loads none has no size.
- An image a content security policy refuses, or whose URL has none, is `complete` before its `error`. One the page had loaded before
  the policy came fires it ahead of a timer set after its `src`.
- An image a CSS rule asks for takes its server's time on the page's clock while the page's timers go on.
- **A find waits for an image a script is loading**, whose `onload` may bring what it looks for, as long as the app takes over it:
  it gave up after 0.1 s once the page had loaded.
- `createImageBitmap()` with `imageOrientation: 'flipY'` flips a photograph as it is shown, once turned as its EXIF data says.
- `link.as` is `''` for a worker's or a worklet's destination, as in Chrome and Firefox.
- A `fatal` `TextDecoder` starts anew after a decode that threw, a streaming one too.

### Memory

- What a session keeps past a reset is bounded: the room a page of tens of thousands of nodes took goes back after some
  visits that don't need it, and the HTTP cache keeps 16 MB at most of the pages and JSON the app is asked for again at each use,
  where it kept up to 256 MB of them.
- The process keeps 512 MB of decoded images, where it kept 512 images of any size, and 256 MB of compiled scripts, the others read
  from disk again: a big inline script with a request's own data in it added one per visit.
- Each window, frame of another site and worker takes some 9 MB less: V8's snapshot is in memory once, where each had a copy
  (rusty_racer 0.2.11). And one that starts no longer stops the app server's threads while V8 makes it.

### HTML insertion

- **`appendHTML()`, `prependHTML()`, `beforeHTML()`, `afterHTML()` and `replaceWithHTML()`**, and their `Unsafe` counterparts, put
  sanitized markup, or markup as it is, into an element or a shadow root and beside a node.
- **`streamHTML()`, `streamAppendHTML()`, `streamPrependHTML()`, `streamBeforeHTML()`, `streamAfterHTML()` and
  `streamReplaceWithHTML()`**, and their `Unsafe` counterparts, give a `WritableStream` that parses what it is written into the
  page as it comes.
- A custom element that misnested markup of a page moves has its `disconnectedCallback` and its `connectedCallback` with each move,
  before what follows is parsed, however deep it is in what moves.
- A script or a frame in a part of the page that a script had taken out as it was parsed, and that misnested markup puts back in,
  runs or loads.
- `document.write()` shows all that the next write can't change: a character reference its `;` has ended, and text in a CDATA
  section.
- A `<style>` that `document.write()` has left open has no sheet until it is closed.
- `innerHTML` and its like make the elements of an element of a namespace of its own in that namespace, where they had none.
- The `runScripts` option of `setHTMLUnsafe()` and its like has the scripts of the markup run.
- Trusted Types make the options of a parse too: `createParserOptions`, a policy's and the `default` one's.
- A script of a `createContextualFragment()` in an XML document does not run.

### Installation

- The platform gems' extension is optimized by a profile of what it runs: the driver's own work — a visit, a click — takes about a
  tenth less time, 2 to 4% of the whole of a suite whose app does most of the work. A source install, or a checkout's
  `rake compile`, builds as before; `rake optimized:compile` makes the same in a checkout.

## 1.1.0 (2026-12-28)

Ruby 4.1, and the web platform a good deal further: the Navigation API, view transitions, compression streams, content
security policies, bidirectional text, what an editor does with a user's keys, and screenshots nearer to a browser's.
Actions and scripts answer as Capybara's Selenium driver does in more places; see "Upgrading from 1.0" at the end for
what an existing suite may have to change.

### Installation

- **Ruby 4.1**: the platform gems carry a build of the extension for it, beside those for 3.3, 3.4 and 4.0.

### Navigation API

- **`window.navigation`**: `navigate` events of links, forms, `location`, `history` and the test's own `go_back`,
  `go_forward` and `refresh`, with `intercept()` (its `precommitHandler`, focus reset and scrolling too), `entries()`,
  `traverseTo()`, `transition`, `activation` and the rest. A find or a visit waits for an intercepted navigation's handlers
  as for any other work of the page. `pageswap` fires as a page goes on to another.
- A frame's `pageshow` comes after its `<iframe>`'s `load`, and a link, a script or a form leads no page to a `file:` URL, as in
  Chrome and Firefox.
- **`beforeunload` is asked as a script navigates**: inside `location.href = …`, `location.reload()`, `navigation.navigate()`,
  `open(url, '_self')`, `history.go(0)` or an assignment to an `<iframe>`'s `src`, before the next line of the script runs, and
  inside `close()` of a pop-up, as in Chrome and Firefox. A form's submission, a link and going back ask later, as before.
- **A click on an `<iframe>` element is on what its document has there**, of whatever origin, as a WebDriver's is — and so are
  `hover`, `right_click`, `double_click` and `drag_to`. The pointer leaving a frame for the page around it gives the frame's
  document its `pointerout` / `mouseout` events, and coming into one by `within_frame` the page its own. Where the page
  takes the frame away as the pointer comes to it, a click is on what is there now, and a right click or a double click raises.
- **A press made in a frame keeps the pointer in the frame's document until its release**, as in Chrome and Firefox: dragged out of
  it, the moves and the release are on the frame's `<html>`, and the page hears nothing. One an element captured
  (`setPointerCapture`) stays on that element, across frames too.
- **A document navigated after its parse and before its `load` loads no more**, as in Chrome and Firefox: `location.href = …` in a
  `DOMContentLoaded` handler leaves it with no `load` and no `pageshow`, whether the navigation makes a document or not. A link
  or a form to a `mailto:` URL leaves them, and a link clicked as the page is parsed, to a download say, has it parsed to its end.
- `location.reload()` reloads the URL the document had as it was called, whatever `history` has done since, in a frame too.
- An `<iframe>`'s `load` comes after its document's own where a script navigated the frame to a document whose `load` waits for something.
- A `navigate` or `beforeunload` listener that changes the page's referrer policy changes nothing of that navigation's Referer.
- An `<iframe>`'s `load` fires for a document whose own `load` handler goes on to another, and again for that one.
- An `<iframe>` of a `file:` URL stays at its document, and `open()` of one returns null.
- A page's getter on `Promise.prototype.constructor` is not called by the platform's own promises.
- An error of an inline script is reported at the URL its document had as the script ran, whatever `pushState` made of it.

### Compression and storage

- **`CompressionStream` and `DecompressionStream`**, in windows and workers, for `gzip`, `deflate`, `deflate-raw` and
  `brotli` (Firefox's, not Chrome's), with the bytes the browsers make of a small text and their errors for corrupt, cut
  short and trailing input. A `gzip` or `deflate` response that refers to bytes before its start fails to load too, where it
  had zeros for them.
- A `deflate` response with no zlib header and more than three bytes after its data fails to load, and so does a `gzip` one
  of a wrong header however short it is; one of the first byte alone is empty.
- **`navigator.storage`**: `estimate()` counts what the origin's IndexedDB databases, caches and `localStorage` hold, against a
  quota of 10 GiB; `persist()` and `persisted()` answer `false`, as a headless Chrome does.

### View transitions

- **`document.startViewTransition()`**, its promises, `types`, `skipTransition()` and `document.activeViewTransition`;
  `view-transition-name` and `view-transition-class`, the `::view-transition` pseudo-elements with their styles and
  animations, `:active-view-transition` and `:active-view-transition-type()`. A transition runs on the page's clock: the
  driver waits for one as for any short animation, so what a test looks for after it is the page as it ends up, and a click
  that lands on a longer one is retried until it is over, as a click under any other overlay.
- **`@view-transition { navigation: auto }`**: transitions from a page to the next of its origin, with the `viewTransition` of
  `pageswap` and `pagereveal`. A test's own `visit` and a reload begin none, as in the browsers.

### Content Security Policy

- **A page's Content Security Policy is enforced**, its headers' and its `<meta>`'s: scripts, `eval` and event handler
  attributes, styles, every kind of request (each hop of a redirect too), workers, frames, form submissions and `<base>`,
  with nonces, hashes and `'strict-dynamic'`. `frame-ancestors` and `X-Frame-Options` decide who may frame a page. What a
  test itself runs (`execute_script`, …) is not held to the page's policy.
- **Violations are reported**: `securitypolicyviolation` events, `ReportingObserver`, and the requests of `report-uri` and
  `report-to`. **An app's report controller now runs in its tests, so an error it raises fails the test**, as any server
  error does. No find or visit waits for a report; `page.driver.await_reports` does, for a test of what the app did with
  it.
- **A policy's `'report-sha256'`, `'report-sha384'` and `'report-sha512'`** have the hash of each script reported to its
  `report-to` endpoint.

### Screenshots

- **Inline SVG, the documents of iframes, and `opacity`** are painted, and text in a rotated, skewed or stretched box is
  drawn turned.
- **Screenshots paint what an ordinary page's boxes are decorated with**: `background-image` (pictures and gradients, with
  sizing, repeating and `background-clip: text`), `border-image`, every border style, collapsed table borders,
  `box-shadow`, `outline`, `mask-image`, `text-decoration` and `text-shadow` — and what is inside a form control: a
  checkbox's tick, a radio button's dot, a select's arrow, a range's thumb, a progress bar, a date's fields, a file input's
  button and file names.
- **Graphical effects are painted**: `filter` (its functions, and an SVG `<filter>` of the page), `backdrop-filter`,
  `mix-blend-mode`, `background-blend-mode`, `isolation`, and a mask that is a `<mask>` element or goes by luminance. The
  edge of a `clip-path` or a rounded clip is anti-aliased, and so is a canvas's `clip()`.
- The `clip-path` of a box broken over columns goes by the whole of the box, and its `clip` and `overflow: clip` clip
  each of its pieces, in screenshots and for clicks.
- What reaches out of a column — text too long for its line, a wide box — is under what is in the next one, and an
  `overflow: clip` or `overflow-x: clip` box broken over columns clips it by the column.
- **A `box-decoration-break: clone` block has its padding and border in every column it is in**, with room for them there.
- **3D scenes are painted as they are seen**: a `backface-visibility: hidden` box shows its front alone — a flip card one of
  its two sides — and the nearer plane of a `transform-style: preserve-3d` scene is over the others. Clicks,
  `elementFromPoint` and Capybara's obscured check go by the same, but that a positioned element in a side turned away
  can still take the hit where nothing is over it, as in Chrome and Firefox.
- **Text right in a scrolled box is painted where the box is scrolled to**, as what is in the elements in it was, and a
  `background-attachment: local` moves with it. A point beside a scrolled box finds no text that is scrolled out of it.
- **An SVG image is styled as a document is**: its style sheets in whole (`var()`, `calc()`, media queries, any selector),
  CSS transforms, on gradients and patterns too, `rem` and the root's `font-size`, and the background of its root. And a
  filter's `<feImage>`, of an image or of an element, in it and on the page.
- **A `<use>` of another document** of the page's origin, `<use href="/icons.svg#name">`, draws what it names, which has a box
  and is hit.
- What a `<use>`d element of another document holds is shown too: its `<image>`s, and what the `<use>`s in it name in a third.
- A background and a video's `poster` of another origin are painted, and an `<image>` in an SVG image at its own size where it
  gives none.
- **A canvas's `bitmaprenderer` context** (`ImageBitmapRenderingContext`), a page's and an `OffscreenCanvas`'s.
- **A canvas context's `filter`** is drawn through: the filter functions, and a `url()` of the page's own `<filter>`.
- **`canvas.transferControlToOffscreen()`**: the canvas shows what the OffscreenCanvas draws, on the page or in a worker, as
  chart libraries that render off the main thread (ECharts, Chart.js in a worker) have it.
- **An SVG image's `<foreignObject>` is drawn**, as libraries that make an image of an element have it (html-to-image,
  dom-to-image), and the border, padding, background images, outline, shadow, mask and rounded corners of its root; its text
  is set in the `@font-face`s whose `data:` URLs it holds.
- Counters and the numbers of lists count in an `<svg>`'s `<foreignObject>`, a page's or an SVG image's.
- An SVG image is drawn however deep its elements nest: 20,000 levels were a `SystemStackError`.
- Each filter of an SVG element's `filter` list has a region of its own — a `blur()` before a `url()` of a flood drew nothing —
  and one of a turned element is turned with it.
- What an SVG image's filter brings in from past its edges is drawn in a group with an `opacity`, a clip or a mask too.
- An SVG image too large to be drawn whole is drawn on a canvas, in a pattern and in an `ImageBitmap`, and an SVG document whose
  root has no `xmlns` is a broken image, as in browsers.
- A PNG whose data fails its checksum, or that is cut short, is drawn as far as it can be read, as in Chrome and Firefox.
- `createImageBitmap` rounds the dimension its resize leaves out up, and refuses an SVG document's `Blob`.
- A canvas is tainted by a `<feImage>` of another origin that failed to load, or has a `crossorigin`, too.
- **Images of `content` and `list-style-image`** are shown: in a `::before`, an `::after` and a `::marker`, taking the room they
  do in a browser, and one that is all of an element's own `content` in place of what is in it (`visible_text` is empty then).
  A list item's first line is as tall as a taller marker beside it.
- **An SVG image is drawn at the size it is shown at**: in an `<img>`, a background, a border's image, an SVG `<image>` or on a
  canvas, its `viewBox` fits that size, and one with no size of its own fills it, where its left third was shown.
- A multi-column scroller scrolls to the far edge of its last column, however little is in it.
- **A `::first-line` is painted with its background, its `text-decoration` and its `opacity`**, which fades all that is on the
  line: its inline boxes, images and form controls too.
- An underline, or any `text-decoration`, goes on across all the white space of its line — beside an image or an inline block,
  and at the ends of a `white-space: pre` one — and under a list marker inside its item.
- `will-change: position` makes a stacking context.
- `column-rule` and `mask` are read back without what is initial in them (`10px`, not `10px none currentcolor`).
- `progress()` computes in a stylesheet, and `fetch` called on another object (`api.fetch(url)` of a bare `{ fetch }`) rejects.
- A percentage in the `transform` or `transform-origin` of an SVG element is of its `transform-box`.
- `getComputedStyle(el).transform` has an SVG element's `transform` attribute, and a gradient's and a pattern's too, which an
  animation or a transition of it starts from.
- `transform-box: content-box` and `fill-box` are followed on HTML boxes.
- What a `<use>` shows is measured by the rules that match in its own shadow tree.
- A `clip-path` on an inline box broken over lines or around a block clips what is in it by its first piece.
- `box-decoration-break: clone` gives an inline box its margins, borders and padding on every line, and its lines room for
  them — and on each part right-to-left text splits it into.
- **`margin-trim` on a block container** trims the margins at the edges it names, and those that collapse with them, as in
  Chrome.
- `text-transform: capitalize` goes on with a word past a soft hyphen, a mark or a middle dot (`ab&shy;cd` is `Abcd`), and starts
  one after an inline-block, a block and an apostrophe that begins it (`'tis` is `'Tis`), in `innerText` too.
- `text-transform: capitalize` writes a word's first letter in title case (`ǆ` as `ǅ`, `ß` as `Ss`, Georgian as it is), and
  leaves a circled letter alone.
- **`@counter-style` rules** define what a marker and a `counter()` write: every system, `extends`, ranges, padding and fallbacks,
  in the page's sheets and a shadow tree's, and as a script changes a rule.
- `letter-spacing` is not added to the letters of a cursive script (Arabic, Syriac, Mongolian, …).
- **White space alone in its element** (`a<b> </b>b`), or between two images, has its rect, its carets and its place under a
  point, and stays between its element's margins in right-to-left text. A point where one text node ends and the next starts
  finds the one it is on.
- A Range over a tab in preserved text is as wide as the tab, and one over white space its line removed, or over a line feed,
  has a rect of no width there.
- **Lines break at punctuation where both browsers break them** — before an opening bracket after a closing one or a comma
  (`f(a)(b)`), after a question mark (`/search?q=a`) — and in Japanese and Chinese text not before a closing bracket, a full
  stop, a `々` or an ellipsis, nor after an opening bracket.
- A line breaks on either side of an emoji (`😀😀😀` wraps), and never inside one.
- A line breaks after a hyphen before a symbol (`x-★`), and `overflow-wrap` breaks between two elements' characters that
  `word-break: break-all` holds together. A soft hyphen before another element shows its hyphen only where that fits.
- A full-width percent sign goes with the digit or the letter after it (`5％a`), a combining mark with the character before it,
  and a line does not break at a soft hyphen before an exclamation mark or a closing bracket.
- **`word-break: keep-all` keeps the letters of a word together**, Chinese, Japanese and Korean ones too.
- `word-break: break-word` breaks a word that does not fit, as `overflow-wrap: anywhere` does.
- The spaces that hang at the end of a `white-space: pre-wrap` line, and an ideographic space there, make nothing scrollable,
  in an inline element as in the block's own text.
- `innerText` keeps the white space beside an image, a video or a canvas that starts a line, and drops a line feed beside a zero
  width space.
- `innerText` keeps the white space before or after a float, a positioned box and a `<select>` in a line of text, and an
  option's in a closed drop-down is its text as written.
- A `min-content` box holds the padding of an empty inline box after its last space, or after a space of `break-spaces` text,
  and no longer counts it with the word after that.
- `text-transform` follows the language of the text: Turkish and Azeri `i` is `İ`, Greek capitals lose their accents, a Dutch
  `ijs` is `IJs`, a Lithuanian `i` keeps its dot under an accent. What is several letters in its other case (`ß`, `ﬁ`) is laid
  out and painted so, and the label of an `<input type=button>` is as wide as its case is.
- `innerText` of a slotted element shows the space at its ends that the line of its slot shows, and a list item with its marker
  outside has the text of a `::first-line` round the list as it is written. Reading it is cheap on a page whose `::first-line`
  changes the case.
- `getSelection().toString()`, and what a copy puts on the clipboard, has one line feed for a `<br>` and the end of the block it
  ends, the lines of what is `visibility: hidden`, and none round a float, an unselectable cell or a row with nothing in it; and
  one that ends where a block starts, as a triple click's, has the line feed before that block, an empty one with more after it
  too. White space before a hidden element is kept where the line goes on after that. A copy takes the text of a `<textarea>` too.
- `document.caretPositionFromPoint()` answers in an SVG's text, and at the start of a field that shows a placeholder or nothing;
  **`document.caretRangeFromPoint()`** is there beside it, as in both browsers.
- `innerText` of an inline element keeps the space at its ends that its line shows (` c ` for the `<b>` of `a<b> c </b>d`), and
  the space beside a `visibility: hidden` element is kept where it takes room.
- A box given the width it measured (`el.style.width = el.getBoundingClientRect().width + 'px'`) keeps its text on the same
  lines.
- **A block's first line is broken in its `::first-line`'s font, spacing and case**, the lines after it in the block's own, and is
  painted, measured, pointed at and read by `innerText` in them.
- **`::first-letter` is modelled**: which characters it takes, its own font, colour, `text-transform`, margins, borders and
  padding, and drop caps (`float`). The geometry of the text, `getComputedStyle(el, '::first-letter')`, `innerText`, hit
  testing and screenshots all go by it; `find` and `text` see the text as it is written.

### Embedded documents

- **`<object>` and `<embed>` hold documents**: an HTML, XML, SVG or text resource is loaded in a frame of its own, with
  its scripts, its `contentDocument` and its place in `window.frames`; an image is shown as one, and an `<object>` that
  can show neither shows its fallback content. There is no viewer in them for a PDF or another plugin's type.
- **`<frameset>`** lays its frames out by its `rows` and `cols`, nested ones and the room of their borders included.
- A frame's `srcdoc`, `about:blank` or `blob:` document has the content security and referrer policy its page had as the
  frame's navigation began: not one of a `<meta>` that came after.
- **`<iframe loading="lazy">` is loaded as it nears the viewport**, as in Chrome and Firefox: one far down the page makes no
  request and is at `about:blank`, to `within_frame` too, until the page is scrolled near it (`scroll_to`, a click on it), its
  `loading` is changed, or a link or a script navigates it. One in a closed `<details>`, or that is `display: none`, waits to be shown.
- An `<iframe>` with a `srcdoc` is loaded again as its `srcdoc` is set, to the value it had too, and no more as its `src` changes.
- `<meta name=color-scheme>` is read: a page it says is dark has a dark canvas and dark system colours.

### Editing

- **`document.execCommand` carries out the formatting commands**, over any selection, as Chrome and Firefox do where they
  agree and by the execCommand draft where they differ: `bold` and the other inline styles, `foreColor` / `hiliteColor` /
  `fontName` / `fontSize`, `createLink` / `unlink`, lists, `indent` / `outdent`, the `justify…` commands, `formatBlock`,
  `removeFormat`, `insertHorizontalRule` and `insertImage`, with `styleWithCSS` and `defaultParagraphSeparator`. A style
  turned on with nothing selected applies to what is typed next, and `queryCommandState` / `Value` / `Indeterm` agree with
  it all.
- What a command leaves behind is the browsers' markup: `createLink` and `unlink` leave the rest of a link as it was, a
  second colour or size goes on the `<font>` or `<span>` that is there, an alignment on the paragraph itself, a list
  toggled off leaves bare lines, and `outdent` takes a `<blockquote>` off whatever its attributes.
- **A space typed beside an element is a no-break space** (`<a>link</a>&nbsp;x`), as Chrome and Firefox have it: match
  such text by `have_text`, which takes it for a space, rather than by its HTML.
- **Enter in an editor's own text makes two paragraphs** (`foo|bar` is `<div>foo</div><div>bar</div>`, as in Firefox;
  Chrome leaves the first line bare), a line break in a `plaintext-only` one, and a paragraph split in two no longer
  repeats its `id`.
- **Backspace and Delete between blocks** join two of the same kind whole and otherwise the first line alone, keep the
  `white-space` and styles of what they move, delete a run of collapsed spaces as the one space it shows as, and empty
  the table cells a selection spans without removing them. Delete takes a whole user-perceived character.
- **Backspace in an empty heading, item or quotation at the start of an editor** leaves a plain line, and one that deletes a
  paragraph and up to a list's item leaves the item in its list.
- What is typed after the `<br>` that ends a paragraph, and inline markup inserted there, goes before it; a block or an
  `<hr>` inserted at the end of that line goes after the paragraph, which keeps its `<br>`. A style put on a line's last
  word leaves the line's `<br>` where it is. Text typed at the end of a link is in the styles the link's text has, not in the
  link, as in Firefox (Chrome does so where a deletion joined the text there).
- Enter in an editing host that is a `<span>`, an `<a>` or another phrase's element breaks the line, whatever its `display`,
  and in a `<pre>` after its last line feed goes before that. With `styleWithCSS`, `indent` writes the margins of its
  `<blockquote>` as Chrome does, and `foreColor` splits a `<font>` that says the colour already. An `align` that says the
  alignment asked for stays.
- Delete before a non-editable block, or several, joins the next line there is past them, and does nothing where there is none.
  A rule or a list put in the place of a selection across blocks leaves no empty block behind. Text typed after
  deleting back to the end of a link is in none of the link's styles, and an undo puts a `<br>` typing moved back in its place.
- **A selection in a shadow tree** is one `getSelection()` shows, as in both browsers. `styleWithCSS` and
  `defaultParagraphSeparator` can be set whatever has the focus.
- `insertHTML` and `insertImage` put what they insert outside the inline styles at the caret, a list inserted in a list item
  becomes its siblings, and a selection a script sets in an editing host focuses that host. On an XML document the editing
  APIs throw an `InvalidStateError`.
- **An image laid out as a block** (`img { display: block }`, as many a reset has it) is a line of its own: the caret stops on
  either side of it, what is typed there goes on its own line, and Backspace at the start of the text after it, or Delete at
  the end of the text before it, no longer deletes the image.
- **A caret between blocks, or in white space the page does not show**, moves by the arrows, Home, End and the page keys from
  where a browser draws it: the text beside it, or the block after it. Down into a row of flex or grid items goes to its
  first, Up to its last; and a key that moves no caret scrolls nothing.
- Formatting a long selection is nearly as fast in a page whose style sheet has `:nth-child()`, `:last-child` or `p + p`
  rules as in one without them.
- A style put on text keeps the `<br>` that ends its paragraph, and leaves that text selected, inside what is round it.
- Delete in an empty flex item, float or positioned box removes it and goes on to the next line. Enter after a line feed that
  `white-space: pre` keeps leaves the first part as tall as it was, and a subscript put in an element with a `vertical-align`
  of its own splits the element.
- `insertHTML` at the end of a paragraph or a heading leaves what its markup ends with in no copy of that; a link amid text
  that is given a colour keeps its own; and what is typed after a line break that ends a styled part is in that style no more.
- **White space beside an edit** is left as the browsers leave it: a line feed of the source becomes the space it shows as, a
  space hidden at a line's end goes with what is typed or deleted there, and one beside an inserted image, rule or fragment is
  kept as `&nbsp;`. An image is inserted outside a link it is at the edge of, and Enter in a link goes on in it.
- **The arrows** step over an emoji sequence or a letter with its accent as one character, and with Control over images side
  by side as one word; Up or Down out of a row of flex or grid items and back returns to the item left. `fontSize` puts its
  `<font>` on text that has the size already, an `<h2>`'s say, but for the default one.
- **Undo and redo**: Control + Z, Control + Shift + Z and Control + Y sent by `send_keys`, and `execCommand('undo')` /
  `('redo')`, step through the edits of an editing host, a text field and a `<textarea>`, with their `beforeinput` and
  `input` events (`historyUndo` / `historyRedo`) and the selection put back. A run of typing is one step, and each command,
  cut and paste another; an edit whose `beforeinput` a page cancels leaves none, and a `value` a script sets clears the
  field's history.
- **Date and time fields take keys as their browsers' do**: each of the month, the day, the year, the hour … is stepped by Up
  and Down and typed on its own (`send_keys('03152026')`), Left, Right and Tab going from one to the next — Tab leaves the
  control after its last and its picker's button; Backspace empties one, and a control half filled in is invalid. Up and Down
  keep to `min`, `max` and `step`, as in Chrome. A value sent whole (`send_keys('2026-03-15')`) is still the field's, in place
  of the one it had, and `set('')` leaves the keys to come at the first field.
- A click on a half of a number field's spinner steps it, and a range moves by Left, Right, Page Up, Page Down, Home and End.
- A number typed as far as its decimal point (`4.`) says `change` as the field is left.
- `set('')` on a field with nothing to clear does nothing, as WebDriver's: no event, and the focus stays where it was. The text
  a field was cleared of, typed again, is a `change`.

### Layout

- **Vertical writing modes** (`writing-mode: vertical-rl` / `vertical-lr`), boxes of another writing mode than their
  parent's included.
- **CSS anchor positioning**: a popover, a menu or a tooltip is where its anchor has it. `anchor-name`, `anchor-scope` and
  `position-anchor` (a popover's own anchor being the button that opened it), `position-area`, `anchor()`, `anchor-size()` and
  `anchor-center`, and the scrolling of the anchor; `position-try-fallbacks`, `position-try-order` and `@position-try` for a
  box that would overflow; and `position-visibility`: a box whose anchor is scrolled out of sight can't be clicked. A
  transition between two anchored places jumps to its end, as in Firefox.
- An absolutely positioned box whose `left` and `right` (or `top` and `bottom`) cross stays at the side its containing block's
  text starts from, its percentage margins and padding are of that block's inline size, and one of another writing mode is as
  wide as its `width: max-content` has it between two insets too.
- `justify-self`, `align-self` and the container's `justify-items` align an absolutely positioned box with no insets where it
  would have been in a block container, as in Chrome (Firefox leaves it at the start).
- **Bidirectional text** is put in its visual order (`direction`, `dir`, `unicode-bidi`, `<bdi>` / `<bdo>`),
  numbers with a space between them (`12 34`) too.
- **`line-break`**: `anywhere` breaks a line between any two characters, and `strict`, `normal` and `loose` before a small kana, an
  iteration mark, a `〜` or, in Chinese and Japanese, a `・` or a `％`, by the text's language.
- **The system fonts of the `font` shorthand** (`font: caption`, `menu`, `status-bar` and the rest), each `16px Arial`, as Chrome's are
  with no desktop to ask. A canvas's `font` takes them for the same.
- A `matrix()` or a `matrix3d()` under `zoom` is moved as far as the zoom has it, and a `zoom` between an element and the parent it
  inherits a length from is counted, as in Chrome. `computedStyleMap()` tells lengths unzoomed, as `getComputedStyle` does.
- `polygon(round 10px, …)` rounds the corners of a `clip-path` or an `offset-path`, as in Chrome, and an `offset-path` takes a fill rule
  in its `polygon()` and `shape()`.
- `CSS.supports('at-rule(@layer)')`, `font-format(woff2)` and `font-tech(variations)`, and `@supports` of them, answer as in a browser, and
  a `src` of an `@font-face` whose `format()` or `tech()` is of none of those is passed over with no request.
- **Grid**: `subgrid`, baseline alignment, and `getComputedStyle`'s `grid-template-columns` / `-rows` as the tracks laid
  out. A percentage padding or margin counts as nothing in what an item asks of its track.
- **Multi-column layout** (`columns`, `column-gap`, `column-fill`, `column-span`, `column-rule`, `break-before`,
  `break-after`, `break-inside`, `orphans`, `widows`): the content is broken into columns, so what is in the second one is
  found, measured and clicked there — the items of a flex or grid row, the cells of a table's and a float each by itself.
  A container in the columns of another is broken with them. A `column-span: all` box is out of what is around it in the
  container for what is drawn and clicked too: no `opacity`, `clip-path`, `overflow` or `z-index` between the two applies to
  it.
- **Sizes of `stretch`** (`-webkit-fill-available`), as a width, a height, a `min-height` or a `max-height`, fill the room
  the box is in.
- **Flexbox**: a shrink-to-fit container whose column wraps is as wide as all of its columns; a column's
  `align-items: baseline` lines vertical text up; a wrapping column with a `max-height` flexes and justifies each of its
  lines in one height; an item of a column shrinks by the height it declares, whatever its `max-height`; a shrink-to-fit
  row (a nested one, a float, `width: max-content`) takes an item that may grow and shrink for as wide as its `width` or
  its content, not its `flex-basis`, and one that may not grow or shrink for as wide as its content or its `flex-basis`;
  a `<table>` with a `flex-basis` of `max-content`, `min-content` or `fit-content` is laid out by its columns, where the
  whole page had no layout; those keywords size an image, a form control, an item with an `aspect-ratio` and a vertical one,
  which were 0 wide; and `fit-content` leaves room for the item's padding and borders;
  `justify-content: left` / `right` are sides of the page.
- **`aspect-ratio`** sizes a flex item from the height its line or its column gives it, a grid item stretched down its area,
  a box of a vertical writing mode and a form control.
- A `<textarea>` with nothing in it has a `scrollHeight` of a line, as a script that fits one to its text reads it.
- A table row is as much of the table's height as the percentage height of one of its cells asks for, and a `<form>` among
  a table's rows takes no room.
- **A damaged web font is refused**, as in Chrome and Firefox: one with a WOFF header that doesn't add up, a table every font
  needs missing, or one of those that doesn't parse. `load()` rejects, and an `@font-face` goes on to its next source.
- A length in `ex`, `ch`, `cap` or `lh` follows a web font that arrives after another style sheet has.
- **The top layer**: modal dialogs, popovers and their `::backdrop` are laid out, painted and hit above the page.
- **List markers** are boxes, and `counter()` and quotes are counted; `-webkit-line-clamp` and the legacy `-webkit-box`
  are laid out.
- An inline box holding a block is broken around it, so its size and its client rects are a browser's. A positioned
  `<html>`, table rows and cells moved by `position: relative`, floats written in the middle of a line, and empty inline
  boxes' line heights are too.
- A character the first font lacks is set in the next family of the list that has it, and raises its line as that font
  asks.
- A drop-down `<select>` is as tall as its font asks, not always 19px; one of `appearance: none` keeps no room for an
  arrow, and `zoom` sizes a checkbox, a radio button, a colour input, a meter and a progress bar with the rest.
- A `<button>`'s content is centred in a button taller than it, and `align-content` places the contents of any block and
  table cell. A checkbox or radio button of `appearance: none` is a box like any other, with the `::before` / `::after` it is
  drawn with; a list box is as wide as its options and shows its groups' labels and its options' `label`s; a progress bar
  and a meter are sized by their font; and an absolutely positioned control fills the room between its insets, or as much
  as its `aspect-ratio` makes of it.
- **`field-sizing: content`**: a `<textarea>`, a text field or a `<select>` is as large as what it shows, and grows and
  shrinks with it.
- A list box whose options have a percentage padding is as tall as they are.
- `elementFromPoint` over an option of a list box answers the option, and a click at a point of the box lands on it, as in
  a browser.
- A script that nests elements tens of thousands deep no longer crashes the process, and neither does a style sheet's
  text: rules, selectors and functions are invalid past 75 levels of nesting, as in Firefox.
- **Floats**: a box beside floats stands as a browser puts it (its margin under the float, below floats that leave it no
  room, lines moved by a float later in them), an empty box that clears them stands at their bottom whatever margin is
  above it, a float's shrink-to-fit parent is as wide as the widest row its floats make, and a page of thousands of floats
  is laid out in near linear time.
- **Tables**: the columns of an automatic and of a fixed table are sized as in a browser, percentages, `min-width` and
  `max-width` among them, and `visibility: collapse` takes a row or a column out.
  A table with percentage columns inside a flex or grid container or a cell asks for its columns' own widths, an empty first
  `<tbody>` is at the table's top, and `<center>` and `align` no longer move the blocks of a table inside them.
- **How far a box scrolls** (`scrollWidth`, `scrollHeight`) counts transformed boxes, lines beside block children, glyphs
  taller than their line and a last child's margin; it leaves out what `overflow: clip` or paint containment cuts off,
  what has no area (a collapsed menu, a `scale(0)` popup), what an `<svg>` draws, and an absolutely positioned box whose
  containing block is further out.
- **`position: sticky`**: a box holds for as long as its scroller scrolls, sticks from where the sticky box around it has
  stuck, keeps its margins in its containing block, and is held by its start where it is larger than its scroller. An
  inline box sticks too.
- **Scroll snapping** (`scroll-snap-type`, `-align`, `-stop`): a carousel scrolled by a script, or by a scroll into view,
  comes to rest at a slide, and stays at it as the layout around it moves. `scroll-padding` keeps what is scrolled into
  view, by a click too, out from under a sticky header.
- **Scroll anchoring** keeps the page in place under a fixed or an absolutely positioned header too, and where what it shows
  is taken out and put back.
- **A box that is no scroll container for now** (`overflow: visible`, `display: none` or `table`) reads a `scrollTop` of 0,
  moves its content by none, and is where it was once it scrolls again.
- **Lines**: text of `vertical-align: top` or `bottom` hangs from the edge of its line and that of `middle` is aligned by its
  line height, `::first-line { line-height }` is the height of the first line, and a `<wbr>` alone makes one.
- **A `line-height` keeps its fraction**: lines of `15px` at `1.5` are 22.5px apart, not 23, so what is below them moves up,
  and a `<sub>` or a `<sup>` takes the line height around it.
- A `white-space: nowrap` label or badge that doesn't fit beside what is before it goes to the next line whole, with the
  elements in it.
- **Where a line breaks**: at a zero-width space (`&ZeroWidthSpace;`) and after a space of a fixed width (`&emsp;`,
  `&thinsp;`), which stood in the middle of a word before; at a `<wbr>` at the start of a line; after every space of
  `white-space: break-spaces`, an ideographic one (U+3000) too, whose spaces go on to the next line; after an ideographic
  space and not before one elsewhere; and after a wrapping element's space inside a `nowrap` one. A newline beside a zero-width space is no space.
- **A width measured and set again holds the same lines**, in the digits a page writes it back in
  (`rect.width.toFixed(2)`, `getComputedStyle(el).width`), as in the browsers: a box its text sizes is a whole number of
  1/64px, rounded up. Boxes whose rounded percentages come to a hair more than the whole (`16.67%` six times in 300px) stay
  one row, and `repeat(auto-fill, 33.34px)` is three tracks in 100px.
- **The rectangles of text** (`getClientRects()` of an element or a `Range`): one of no width for a line break alone on
  its line, in a `pre` or by a `<br>`, a line of vertical text in one piece, and the words of a justified line where the
  spaces before them leave them.
- A table cell aligned on the baseline that holds no text lines up by the bottom of its content; a cell of a vertical
  writing mode is as wide as its `width`, `min-width` and `max-width` say, its content aligned across it and as tall as
  its row.
- A flex item of `box-sizing: border-box` shrinks by its content's size, a vertical one's percentage `flex-basis` is of the
  room it has, one of an `aspect-ratio` in a wrapping column keeps its ratio, and such a column is no shorter than its
  tallest item.
- **Pseudo-elements** are styled as elements are: a container query and `@starting-style` reach `::before` and `::after`,
  `::slotted(…)::before` matches, and a container style query follows an animated custom property. A `::before` whose
  `content` becomes `none` ends its animations.
- **An inline element with a block in it, or a `table-cell`, right in a `display: -webkit-box`** is laid out: the page had no
  box at all.
- A block in a horizontal `display: -webkit-box` wraps its text where the box is narrower, and a `<br>` of a table's `display`
  breaks the line.
- The contents of a `<details>` that is a flex or grid container itself are laid out in its contents' box, not as its
  items.
- **A `<details>`'s `::details-content` is a box**: its background, padding, size, `opacity`, `transform`, `position` and
  `::before` are laid out and painted, its content inherits from it, and one that opens and closes by a transition does.
- A `<select>` of `appearance: base-select` stays painted while its picker is open.
- A transition or an animation of `content-visibility` shows the content until it is hidden for good.
- An `<img>`, a `<video>`, a `<canvas>` and a frame compute to `overflow: clip`, at their content box.
- `overflow-clip-margin` shows what overflows a box of `overflow: clip` as far as it says.
- A text's rectangles leave out the white space its line starts with, and a grid or flex container is no
  narrower than its own padding and borders.
- An image's `sizes` takes every length CSS has: `min()`, `max()`, `clamp()`, container units.
- **The document of a frame that is not rendered** (`display: none`, or in what is) is not laid out: what is in it has no
  size, is not visible and is hit by no point, and its CSS animations don't run, until the frame is shown. Its scripts run
  and its computed styles are as before.
- An SVG attribute's `ch`, `ex`, `lh`, `rem`, `vw` and other relative units are of the element's own font, the root's and
  the viewport, on lines, text, gradients, markers, patterns and nested `<svg>`s too. A `<use>` is placed by CSS `x` and `y`.
- `elementFromPoint()` and a click find a `<use>` where what it draws is, an icon of a sprite: they found the `<svg>` — as
  they did for an SVG text, found by the character at the point. A second hit of a page whose sheet of icons has not
  changed takes a fraction of the first's time.
- An `inert` attribute on an SVG element does nothing, as in browsers; an SVG element inside an inert HTML one is inert.
  `<use>`s that reference each other in a cycle draw nothing, and a shape of no size takes no point, by its stroke either.
- **An `offset-path` moves its box**, an SVG element's too: along a `path()`, a `ray()`, a basic shape, a shape of an `<svg>` it
  names by `url()` or a box of what is around it, by `offset-distance`, `offset-rotate`, `offset-anchor` and
  `offset-position`, animated or not — its client rects, clicks, scrollable area and screenshots with it.
- **An SVG text is laid out by all that sets it**: `textLength` and `lengthAdjust`, a `<textPath>` along its path, `writing-mode`,
  `unicode-bidi`, `text-transform`, `xml:space="preserve"`, and the lines a `white-space: pre` keeps — its client rects,
  `getBBox()`, clicks and screenshots with it. What is in an element that is no text's (a `<g>` in a `<text>`) is no part of it.
  Nothing is drawn of an `<a>` in it, or of a `<textPath>`, that is `display: contents`.
- **A Range over an SVG text's characters has its rects**, and its caret.
- An SVG image's `width` and `height` in `ex`, `ch`, `lh` and the like size it by the initial font.
- A disabled control's computed colours, a list box's selected option's, and a `<textarea>`'s `resize: both` are the ones
  Chrome reports.

### Navigation

- **A page the HTTP cache has fresh is shown with no request**, a `visit`'s, a link's and a frame's alike, as in Chrome and
  Firefox: an action whose response allows it (`expires_in`, `Cache-Control: max-age`) no longer runs again on the next
  visit — but for a reload, a POST's redirect to it and its own `<meta http-equiv=refresh>`. No page is kept from one test
  for the next: after `Capybara.reset_sessions!` each is asked of the app again, where the browsers would still show it
  (a service worker's own `fetch` and `cache.add` are answered by the HTTP cache as any script's are).
- **Going back to a page a form's POST made shows the response it had**, with no request, as in both browsers; it was an
  empty page. One sent with `Cache-Control: no-store` still is.
- **A link to a fragment scrolls to it**, as `location.hash` and a page loaded at one do: a `scroll` listener runs, a
  closed `<details>` or `hidden="until-found"` around the target opens (`beforematch`), and `#top` goes to the top.
- **Going back, forward and reloading restore the scroll position** of the page, unless `history.scrollRestoration` is
  `manual`, and of the frames in it, each at the document it had been navigated to.
- **A frame of another origin can't navigate the page around it until the user has clicked or typed in it**, as in Chrome
  and Firefox: `top.location = …` throws a `SecurityError`, and `window.open(url, '_top')`, a link or a form with
  `target="_top"` or `"_parent"` does nothing but say so in the console. A test that clicks the link or the button in the
  frame goes on working; one whose embedded page (a payment or a sign-in widget, say) redirects the whole window by
  itself, from a timer or as it loads, now stays where it was, as it would in a browser. Frames of the page's own origin,
  a redirect to the page's own site, and a frame the page gives `sandbox="allow-top-navigation"` are not affected.
- **A frame can't navigate another frame of another origin** either, as in Chrome and Firefox, clicked in or not:
  `parent.frames[1].location = …` throws a `SecurityError`, and a link, a form or `window.open` that names one goes on to
  the next frame of the name, or opens a new window. A frame of its own origin, or in a page of its own origin, it may
  navigate; and the page may navigate each of its frames.
- **A page can frame itself once**: the frame in the frame stays empty.
- `window[0]`, `window[1]`, … and a frame's window by its name (`window.checkout`) go by the order the frames were
  inserted in, not where they stand in the page; a frame moved is the last.
- A pop-up closed or navigated away from before it loaded anything, or before its `load`, has its `pagehide` and
  `visibilitychange`, and so has a frame navigated away from. `beforeunload` and `unload` have the document as their
  target.
- `visit` of a `blob:` URL the page made shows the blob's document, not the app's 404.
- `pagereveal` is fired at a page's first rendering; `location.ancestorOrigins` leaves out what a frame's `referrerpolicy`
  hides.
- `window.open` resolves its URL against, and is referred by, the page whose script called it; the bars of a popup window
  (`menubar.visible`, …) are not visible.
- `scrollIntoView()` of an element in a closed `<details>` or in `hidden="until-found"` scrolls nothing.
- A page that reloads itself, or goes back, sends the `Sec-Fetch-Site` of the navigation that first led there:
  `cross-site` where another site's page did.
- **A `javascript:` URL no longer cancels a navigation under way**, as in Chrome and Firefox: a handler of
  `<a href="javascript:void(0)">` that sets `location` or submits a form gets where it goes.
- A `location.reload()` a timer calls right after `location = url` was set reloads the page instead of going to the URL, as
  in both browsers.
- A fragment's element that a module script or a `DOMContentLoaded` listener adds is scrolled to.
- `pagehide` and `unload` run in the page before its frames, those in the order they were made, and `window.open` works
  in a `pagehide` handler of a page that goes on to another.
- `document.close()` fires `DOMContentLoaded` before it returns, and `stop()` in a frame the `load` of the page it held up.
- A `beforeunload` listener put on a pop-up right after `window.open(url)` isn't called for its going to that URL.
- A page of a `Cross-Origin-Opener-Policy` that its `Content-Security-Policy: sandbox` sandboxes loads.
- **Going to the URL the page is at adds no history entry**: a second `visit` of it, a link to it, `location.href = …`, or
  a form that gets it. `go_back` after it goes to the page before, not to the same one again, and `history.length` and
  `history.state` (`null`) are the replaced entry's. A form that posts to it adds one, as in both browsers.
- An `<iframe>` whose `javascript:` URLs are set one after another shows the first one's document, and the page's `load`
  waits for it. Removing the last frame the page's `load` waits for fires it before `remove()` returns.
- The page's `load` waits for where a frame goes after a form it submitted made no document (a 204, one its `navigate` listener
  canceled), and comes after the frame's own where that form is to a `mailto:` URL. Where the page waits for something else, such a
  form's `beforeunload` is asked before that `load`. A frame another frame submits a form to is requested first all the same.
- A navigation, or an `open(url, '_self')`, a page makes in its `pagehide` or `visibilitychange` as it goes on to another
  of its origin is followed.
- A pop-up opened at no URL, or at `about:blank`, has a new `window` once it goes to a page: what the opener set on the
  first is gone.
- A timer that clicks a link and then keeps the page busy no longer ends in a `SystemStackError`.

### Page APIs

- `getKeyframes()` of a CSS animation has the keyframes at 0% and 100% its `@keyframes` rule leaves out, and the value a `var()`
  comes to in place of it, as in Chrome and Firefox.
- **A window kept in a property of another is the window itself**: `opener.popup === window` in the pop-up, and
  `frame.contentWindow === window` of the element a frame finds in its parent's document, as in browsers.
- **Two blocks of a `@keyframes` rule at one offset are one keyframe**, as in Chrome and Firefox: `50% { left: 10px } 50% { left:
  100px }` animates to 100px, where it went to 10px and jumped, and `getKeyframes()` reports the one. It applies a style set
  just before too.
- **A strict script's assignment to a name declared nowhere is a `ReferenceError`** at the script's top level too (`'use strict'`,
  a module, `execute_script`), where it defined a global.
- **A `<video>` or an `<audio>` that plays moves on**, on the virtual clock: `currentTime` goes up at the `playbackRate`,
  `timeupdate` fires, `played` has what was played, and it ends — `ended` — or loops at the end. One removed from the page
  is paused, and a `playbackRate` below 0 is a `NotSupportedError`.
- **Text tracks**: a `<track>`'s WebVTT file is loaded as its track is enabled, by `default` or by its `mode`, with `load`
  and `error`; `video.textTracks`, `addTextTrack()`, `track.cues` and `activeCues`, `VTTCue` with `getCueAsHTML()`,
  `VTTRegion`; and `enter`, `exit` and `cuechange` as the element plays or is sought. Cues are not drawn over the video.
- An `error` event says where a value that is no `Error` was thrown (`throw 'x'`), its file, line and column, whatever called
  the code: a listener, a timer, a microtask, an observer.
- An error's `stack` has the page's own frames alone, none of the driver's (`<snapshot>`), on a page and in a worker.
  The driver's are not counted to `Error.stackTraceLimit` in a listener, a timer or an observer, and an error made within
  `Error.prepareStackTrace` has none of them either.
- An error of an event handler attribute (`onclick="…"`) is reported at its line of the document.
- `innerHTML`, `outerHTML` and `page.html` have the text of a `<noscript>` as it is written (`<noscript><img …></noscript>`), not escaped.
- **Navigation Timing**: `performance.getEntriesByType('navigation')`, `performance.timing` and `performance.navigation`
  — which a page that reads `performance.timing.navigationStart` threw at — for the page, its frames and pop-ups, on the
  virtual clock. `performance.now()` is past 0 from a page's first script on, as in a browser.
- **Resource Timing** goes by each response of a chain of redirects: its times by their `Timing-Allow-Origin`, its sizes by
  their CORS, and its steps as long as the app's `sleep`s made them. An `EventSource` has an entry for each connection, a
  frame's 204 one, and what another origin's style sheet asks for none. A page still being sent has no `responseEnd`, and
  `notRestoredReasons` is there.
- An `XMLHttpRequest` or a `fetch()` aborted or timed out before its response has a Resource Timing entry, with no status.
- **What a service worker takes of a request is in its timing**: `workerStart` as the request is offered to it, a
  navigation's `fetchStart` as the worker, activated, has its `fetch` event, and the response's times from the worker's answer —
  or the network's, once it let the request go. An answer of the worker's own has no `transferSize` and no `nextHopProtocol`, and
  a navigation preload has its entry in the worker's timeline and comes in after its server's time, beside the handler.
  An `XMLHttpRequest` a worker answers with a stream completes once the stream is read, with its bytes, an `<img>` whose
  request a worker redirects to an SVG image on the network shows it, and a script or a style sheet redirected so is waited
  for as long as its server takes, as is what a `race-network-and-fetch-handler` route has of the network.
- **What an inline event handler calls by its own name is the page's**: `<body onload="onload()">` ran itself for ever. An
  SVG element's handler has its event as `evt`.
- A prefetch says so (`Sec-Purpose: prefetch`). A `<link>` whose `href` is no URL fires no `error`. A `fetch()` whose
  body fails to decode resolves, and reading its body rejects. A request's own `Cache-Control: no-cache` or `max-age=0` has
  the cached response validated.
- **The CSS Typed OM**: `element.computedStyleMap()`, `element.attributeStyleMap` and a style rule's `styleMap`, the
  `CSS.px(1)` factories, `CSSStyleValue.parse()`, `CSSNumericValue` with its arithmetic and conversions, the `CSSMath…`
  values and `CSSTransformValue` with its components. An animation's `currentTime` and `startTime` take a `CSS.ms(5)`.
- **`CSS.registerProperty()`**: a custom property registered from script has its computed value, its initial one and its own
  inheritance, is interpolated by transitions and animations, and wins over an `@property` rule of its name. The Typed OM
  reads a registered property as what its syntax says (`computedStyleMap().get('--size')` a `CSSUnitValue`), and takes no
  `CSS.px(5)` for a custom property, as in Chrome.
- **The lists of the SVG DOM**: `points`, `transform.baseVal` (and `gradientTransform`, `patternTransform`), a text's `x` /
  `y` / `dx` / `dy` / `rotate`, `requiredExtensions` and `systemLanguage`, each live with its attribute, with
  `createSVGTransform()` and the other makers of an item — what drag handlers and charting code set.
- `SVGSVGElement`'s `getCurrentTime()`, `setCurrentTime()`, `pauseAnimations()`, `unpauseAnimations()` and
  `animationsPaused()`, `document.rootElement`, and an SVG `<a>`'s `download`, `ping`, `referrerPolicy`, `hreflang` and `type`.
- **The other values of the SVG DOM**, live with their attributes: `rect.width.baseVal` and the other lengths, with their
  units, the axis a percentage is of and an absent attribute's initial value; `viewBox` and `preserveAspectRatio`; a marker's
  `orientType` and `orientAngle`; and the enumerations, numbers, integers and booleans of gradients, patterns, masks, clip
  paths, markers and filter primitives, with their interfaces and constants, `createSVGAngle()` and `setOrientToAngle()`.
- **The characters of an SVG text**: `getStartPositionOfChar()`, `getEndPositionOfChar()`, `getExtentOfChar()`,
  `getRotationOfChar()`, `getSubStringLength()`, `getCharNumAtPosition()` and `selectSubString()`.
- Moving or resizing a shape lays the page out no more, and changing one point of a long `points` writes that one alone.
- `Object.keys(window)`, `'0' in window` and `getOwnPropertyDescriptor(window, 0)` have the window's frames.
- `ResizeObserver` gives an SVG element its bounding box, not 0x0, and has no false "loop completed" error for a target
  observed again. `IntersectionObserver` applies `scrollMargin`, and clips by `clip-path` and svg viewports.
  What is in a closed `<details>` or a `content-visibility: hidden` box intersects nothing until it is shown.
- A lazy image that is being fetched (`<img loading="lazy">` near the viewport) no longer holds the page's `load`.
  One in a frame whose scripts are disabled (`sandbox`) is loaded wherever it is, and a change of its `loading` fires no second `load`.
- **Many images of one URL are one request** and one Resource Timing entry, as in Chrome and Firefox, where the response says
  `no-store` or a service worker answers it too. An image whose `crossorigin` changes while it is being fetched, or that goes
  into another document, is asked for again; an image put off (`loading="lazy"`) has no `currentSrc`, and takes a picture the
  page has loaded since with no request.
- `complete` is true at once of an `<img srcset>` or one in a `<picture>` that `innerHTML` makes with a `src` the page has loaded,
  and of an image in a `<template>` or a `DOMParser` document.
- **An `<img>` moved into or out of a `<picture>` shows the source it has there.** A lazy image that has loaded once loads a new
  `src` at once wherever it is, and one put off loads the source that fits the window as it comes into view.
- An image in a frame loads where its response arrives while the frame's parser waits for a script, and the page's `load` with it.
- The page's `load` fires where an image still being fetched loses its `src`, `srcset` or `<source>`, and an `img.decode()` resolves
  where the same image, loaded already, is selected again meanwhile.
- An `<img>` with no `src` fires no `error` where its `<picture>` or `srcset` gives it no source (`<source data-srcset>`), and one
  whose `<picture>` or `srcset` selects an image already loaded shows it with one `load` and no request.
- `moveBefore()` of an `<img>` or a `<source>` into, out of or within a `<picture>` has the source selected again.
- A `srcset` candidate with a descriptor that is none (`1X`, `1x 2x`, `100h`) is left out, one with a density counts beside one
  with a width, and of two of one density the first is taken.
- **The message of an uncaught exception is Chrome's**: `window.onerror`, the `error` events of a window and a `Worker` and
  the console have `Uncaught boom` for a `throw 'boom'` and `Uncaught Error: x` for an Error, where they had the text alone.
  A `Worker`'s `error` event has `null` for its `error`.
- Streams can be transferred with `postMessage`, and used across frames.
- A callback, timer or listener of a frame that has been removed no longer runs; an exception in a
  `requestAnimationFrame` callback is reported.
- `innerText` separates table rows and cells by their computed `display`, and a changed `min`, `max`, `step`, `multiple`
  or `type` sanitizes an input's value.
- `checkValidity()` and a form's submission validate each control as they reach it, so an `invalid` listener that fills in
  or empties a later one is heeded.
- `document.activeElement` is `null` in a page with no `<body>`, `tabIndex` is 0 for `<audio>` and `<video>`, and a form's
  own property names leave out its controls'.
- Keyframes in `em` go by the `font-size` the element is animated to, its own or its parent's.
- `commitStyles()` writes a length in `em` by the font the animation's own effect stack gives, and adds in no animation below it
  that is over.
- A CSS animation ends when its element is moved to where no rule names it.
- A transition paused, reversed or given another playback rate as it runs sends no second `transitionstart` and
  `transitionend`.
- A CSS animation or transition starts, and sends its events, while a `setTimeout` is still to come: a page that gives an
  `animationstart` or a `transitionend` 100 ms to arrive has it by then.
- `getKeyframes()` reports each value serialized (`matrix(2, 0, 0, 2, 0, 0)`, `red`), as CSSOM does, not as it was written.
- **The Fullscreen API** works: `requestFullscreen()`, `exitFullscreen()`, `fullscreenElement`, their events and
  `:fullscreen`, in a frame too (`allowfullscreen`).
- `getSelection().toString()` is the text as it is rendered: no hidden text, a line break between blocks.
- A modal dialog takes the focus from what it blocks as it is shown, and one closed by a form submitted without a
  submitter has the empty string for its `returnValue`.
- `navigator.clipboard.readText()` resolves with the empty string where the clipboard holds no text, and a dialog in a
  shadow tree gives the focus back from an element slotted into it.
- An image that does not decode can't be written to the clipboard (`NotAllowedError`).
- `:lang()` knows the page's `Content-Language`, `:host:has()` matches, and the `webkit…` animation and transition events
  are dispatched.
- Web Crypto refuses malformed RSA keys it used to take, and its RSA no longer leaks a private key through timing
  (CVE-2023-49092).
- **The Sanitizer API**: `Element.setHTML()`, `ShadowRoot.setHTML()` and `Document.parseHTML()`, the `sanitizer` option of
  the methods named Unsafe, and `Sanitizer`.
- Quitting a session whose page had drawn on a canvas could crash the process.

### Customizable selects

- **`appearance: base-select` works**: a `<select>` and its `::picker(select)` with it are the page's to style, with
  `::picker-icon`, `::checkmark`, `:open` and what the options and the select's own `<button>` hold. A click, a key or
  `showPicker()` opens the picker over the page, beside the select; its options have boxes, take the focus and are picked
  as in Chrome, with `input` and `change`; and `select`, `find(:option)` and `text` work on one as on any select. (A list box
  of base appearance, and CSS anchor positioning of a picker, are not there yet.)

### Actions

- **`evaluate_script` waits for a promise**, as Capybara's Selenium driver does: `evaluate_script('fetch("/x").then((r) => r.status)')`
  answers with the status, where it answered `{}` at once, and a rejection raises a JavaScript error. So does `execute_script`
  for a promise it returns (`return save()`), whose text is a function's body now: a `return` in it was a syntax error. One that
  never settles raises `ScriptTimeoutError` after 30 seconds, and one whose document is navigated away from raises at once. A
  test that called something for its effect alone waits for that now, and sees it fail; `execute_script` without a `return`
  does not. The answer of any script is taken once its microtasks have run.
- **`evaluate_script` takes an expression**, as Capybara's Selenium driver, Cuprite and the Playwright driver do:
  `evaluate_script('var a = 1; a + 1')` is a syntax error, where it answered 2. Give it
  `(() => { var a = 1; return a + 1 })()`, or use `execute_script` where no answer is wanted. Of `foo(); bar()` only `foo()`
  runs, as there.
- A script's answer nested more than 250 levels deep raises, and so does an argument, where the rest was cut off untold.
- **A script's answer is WebDriver's**, as Selenium has it from Chrome and Firefox: nil for `NaN` and the infinities, `{}` for
  a function, a Symbol, a BigInt and a Map, an Integer for a whole number, an array for a `classList` or `files`, and a
  reference to its handle for a window (`evaluate_script('open("/x")')` raised). Where the two part it is what WebDriver's
  text says: a Date is `{}`, as from Chrome, where it was a Time (ask for its `toISOString()`), and a DOMRectList or a typed
  array a hash by index, as from Firefox (spread one, `[...list]`, for an array).
- `evaluate_async_script` takes a promise its callback is given for what that comes to, and raises where the promise the
  script returns is rejected.
- **`set` and `send_keys` refuse a field a user can't type into**, as Selenium does — one not displayed (`display: none`,
  `visibility: hidden`, in a closed `<details>`), disabled or inert — with `ElementNotInteractable`, which Capybara retries
  for as long as it waits; its value was written before. A field cleared (`set('')`), a checkbox changed, or an editing
  host filled needs a size, and to be under no overlay that covers the page, too. A file input takes its files hidden or
  not, and a range, a color, and a `Date` or `Time` given to a date or time field are written all the same. A test that
  fills in a hidden field sets its value by `execute_script`.
- `choose` clicks a radio button that is chosen already, as Selenium does, and a checkbox or a radio button is given the
  focus by its click, no longer before it.
- **Nothing in a frame that has no size, or that was hidden before it was ever shown, is visible.**
- **`select`, `unselect` and `option.click` are a click on the select**, as a user's and Selenium's are: it is scrolled to,
  gets the pointer's and the mouse's events, the focus, `input` and `change`, and then a `click` — where `select` fired
  `input` and `change` alone, and `option.click` fired them after a `click` on a drop-down's option, which has no box. A
  test whose page listens for those, or that asserts which element has the focus afterwards, may see the difference. An
  option selected already is left alone by `select`.
- **A list box is selected in as in a browser**: at the press, `input` and `change` before the `click` and whether or not
  that is canceled; with Control and Shift held, and by a drag. Its keys, and a drop-down's, are Chrome's: the arrows with
  Shift and Control, Home, End, Page Up and Page Down, Space, Control + A and typing, the list scrolled to where they go.
  It is scrolled to the option a script selects, too.
- **The page's text can be selected by the mouse**: a click places the caret, a double click selects the word, and a drag
  or a click with Shift held selects up to the pointer, `selectstart` first.
- **So can a text field's and a `<textarea>`'s, and a click in one places its caret where it lands**: `send_keys` after
  `click` types there, where it typed at the end of the value. Capybara clicks an element's middle, so a field whose text
  reaches there, or a `<textarea>` with several lines, takes what is typed amid its text; send `:end` first, or call
  `send_keys` on the field without the click, to type at its end, and `set` replaces the value as before.
- The up and down arrows move the caret of a text field to its ends, Page Up and Page Down that of a `<textarea>` by what
  it shows, and the caret's keys work in a read-only control.
- A click on an empty line of an editor, the first and the last included, places the caret on it, in a column beside
  another's text too, and Up, Down, Home and End stop on a line of images alone. Home and End go past the images among a
  line's text to its ends.
- **The keys that scroll do**: Page Up, Page Down, Home, End, the arrows and Space scroll the box the focus is in, or the page
  once that has no room left; in an editor Page Up and Page Down move the caret by a page. A text field scrolls to its
  caret as it is typed in, and its `scrollLeft` can be set. A key that edits a field or an editor scrolled out of view, in a
  frame too, brings its caret back, and Tab into a frame shows it in the page around that.
- Left and Right go the way the text does in a right-to-left field or paragraph.
- A key that selects text in a field fires `select`.
- The `beforeinput` of an arrow that steps a number field has the value it steps to, and there is none where it steps to none.
- **What is typed in or focused is scrolled into view**: `set`, `send_keys`, Tab, a click on a label and a reported
  validity problem centre the field in the page and in the scroller it is in. `focus()` of what has the focus already, or
  can't take it, scrolls nothing.
- A file saved from a `blob:` URL is saved though the page revokes the URL as soon as it has clicked the link.
- A window opened by a link, a form or `window.open(url)` whose URL turns out to be a download is closed again, so
  `window_opened_by` finds none.
- **`focus()` leaves an element that is in view where it is**, and centres one that isn't; a `<textarea>` scrolls to its caret. That
  of an `<iframe>` scrolls nothing, nor does Tab onto one that lazy loading has put off.
- **A click on a button or a text field in a link follows the link**, unless the button does something of its own.
- `blur()` of a field in a frame leaves the focus in the frame. Nothing in a frame that is not shown (`display: none`,
  `visibility: hidden`) takes the focus or is scrolled.
- `submit` on a `<form>` element itself submits it, and a form whose action is `mailto:` is handed off instead of raising.
- Tab stops at a frame with nothing focusable in it, and deleting next to a frame in an editor removes the frame alone.
- Tab past the last field leaves the page, its `<body>` the active element, and stops at the buttons and fields in an
  editor. The session's `send_keys` reaches a field focused in a shadow tree.
- A link followed by a scripted `click()` no longer replaces a navigation a timer began first.
- A style sheet a service worker answers with is held to its MIME type, as one of the network's is.

### Where Chrome and Firefox agree against the specification

A page that works in every browser is to work here, so what both engines do goes before what a specification says:

- **A `<link>` whose style sheet failed to load** (a 404, a wrong MIME type, no connection) has an empty `sheet`, in
  `document.styleSheets` as well; so has a failed `@import`. `error` is fired as before.
- **A `download` link to another origin is followed as any link is**, and only a response that downloads of itself
  (`Content-Disposition: attachment`) is saved. So is one to the page's own origin that is redirected to another; one to
  the page's own origin is requested as a navigation.
- A form posted to a new window, or to the top, from a frame under another site's page sends its `SameSite` cookies.
- **As the focus goes into a frame, the page's `window` hears `blur`, and `focus` as it comes back**; the `<iframe>` hears
  nothing, unless `iframe.focus()` brought the focus there. Pages that count the clicks into a frame ask
  `document.activeElement` in that `blur`: it is the `<iframe>`.
- `window.focus()` takes the focus out of a frame of the page, and out of one of a pop-up's called from its opener. A frame of
  another origin takes the focus with no click in it (`focus()`, a dialog, a popover), unless its `allow` denies it
  `focus-without-user-activation`, but never by `autofocus`; and a navigation a frame or the page round it intercepts leaves
  the focus where it is, unless its document has something with `autofocus`.
- `clientWidth`, `scrollWidth` and `clientLeft` of a text field leave its inline padding out. `img.x` and `img.y` are where
  the image is in the viewport.
- `scrollIntoView` reads `block` and `inline` in the writing mode of the element, not of its scroller.
- A grid's `auto` rows are as tall as what is in them past the grid's `max-height`; a grid whose rows are sized a second
  time keeps the height of the first; a `subgrid` spans one track unless it says more.
- `<defs>`, `<clipPath>`, `<symbol>` and the like compute to `display: inline`, and are drawn no more than before. An SVG element in
  no `<svg>`, and HTML in a `<g>` or a `<desc>`, have no box.
- `getSelection()` shows a range, an anchor and a focus in a shadow tree. `execCommand('fontSize')` takes a value by the
  number it starts with (`15px`), and a deletion that has nothing to delete has the caret as its target range.
- `HTMLDocument` is an interface of its own, an HTML page's `document` one of it and an XML page's an `XMLDocument`; and
  `DOMParser` answers an `XMLDocument` for XML. `PerformanceObserver.observe` takes `buffered` beside `entryTypes`.
  `surroundContents` makes a mutation record for each node it moves. `copy` canceled with nothing set leaves the clipboard.
- What a service worker makes with `new Response()` is `basic`, for a request of another origin too.
- A buffer that is shared is refused by `Blob`, `XMLHttpRequest`, `WebSocket` and `sendBeacon`; WebAuthn takes a host with
  an underscore and no RP ID with a capital.
- The computed styles of the elements nobody styles are the browsers': an `<rt>` is half the size of its ruby, a text field
  is sized by its border box in quirks mode, a placeholder takes no clicks, and MathML has its `math-*` properties. A length
  is written in six significant digits (`33.3333px`).
- **What is in no flat tree has no computed style** — a child of a shadow host that no slot takes, of an `<input>`, a
  `<textarea>`, an `<audio>` or a `<video>` — and `checkVisibility()` is false of what is in a control and of a drop-down
  select's options, which Capybara goes on finding.
- `width: fit-content(100px)` is no width: neither browser takes it but in a grid's tracks.
- An SVG element where it is not rendered (a `<tspan>` in no text, a `<stop>`, an animation, a shape in a `<text>`) is not
  visible to `checkVisibility()`; an empty `<g>`, `<a>`, `<path>` or `<text>` has a client rect of no size; and
  `ResizeObserver` and `IntersectionObserver` see what is in a `<defs>`, a `<symbol>` or a `<clipPath>`.
- `SVGPoint`, `SVGRect` and `SVGMatrix` are interfaces of their own, which no page constructs or clones, not other names of
  `DOMPoint`, `DOMRect` and `DOMMatrix`: `getBBox()` answers an `SVGRect`, `getCTM()` an `SVGMatrix`. An inner `<svg>`'s and a
  `<symbol>`'s `x`, `y`, `width` and `height` are the attributes', whatever CSS says, and so are a `<use>`'s last two.
- A gradient, a pattern, a `<clipPath>`, a `<mask>` or a `<filter>` that is `display: none`, or in an `<svg>` or a `<defs>`
  that is, applies to nothing, as in Chrome and Firefox; and a pattern that draws nothing gives way to the paint's fallback
  colour.
- `getCTM()` and `getScreenCTM()` leave out the `transform` of an element that has no box, as both browsers do.
- **A response of a `text/*` type nobody knows is shown as text** (`text/markdown`, `text/yaml`, `text/x-log`), where it was
  downloaded, and one of an unknown XML type (`application/soap+xml`) is downloaded, where it made a document.
- An `@import` whose URL does not parse has an empty `styleSheet`, and keeps its media.
- A frame whose `src` is still loading keeps its `contentWindow`'s properties and listeners when that window's `location` is
  set, or `open()` navigates it, as it does for the `src`'s own document.
- **A frame's document opened by `document.open()` or `write()` holds its parent's `load` until it is closed**, or its frame
  removed.
- `navigator.sendBeacon()` encodes its URL's query in the document's encoding, as an XHR does.
- The `load` of a document written into a frame comes after its `DOMContentLoaded`, not amid it, where a handler of that
  removes the last frame it waits for.
- `selectionDirection` is `forward` where it said `none`.
- A keyframe's `var()` follows the property as another animation leaves it, and its `inherit` the parent's animated value.
- `light-dark()` takes images. `CSSPropertyRule.syntax` is the syntax without its quotes.
- A page that sets a property such as `Object.prototype[2]` no longer has it taken for an argument a call left out.
- What a member of one window's prototypes makes of a frame's style value, matrix, point, `Headers` or `FormData` is of the
  frame, and what such a call on a frame's style sheet or animation throws is the caller's.
- In the CSS Typed OM, a gradient, a shorthand and a list one of whose items has no object of its own are plain
  `CSSStyleValue`s, and a two-dimensional `CSSScale` is written with both of its factors.
- A frame's document written and closed by a promise its `load` handler awaited fires no second `load` at the frame.
- MathML's `mathcolor`, `mathbackground`, `mathsize`, `displaystyle` and `scriptlevel` are presentational hints.
- A frame removed by its own `pagehide` or `visibilitychange` handler as it navigates has no `unload`; and
  `location.reload()` of a frame whose `src` is still loading leaves that navigation to go on.

### Upgrading from 1.0

Each is told in full above, under Actions.

- **`evaluate_script` takes an expression**, no statements: `var a = 1; a + 1` is a syntax error. It waits for a promise and
  raises where that is rejected, and a Date is `{}` (ask for its `toISOString()`).
- **`execute_script` waits for a promise it returns**, and raises where that is rejected.
- **`set` and `send_keys` raise `ElementNotInteractable`** for a field that is hidden, disabled or inert. Set the value of a
  hidden one by `execute_script`.
- **`send_keys` after `click` types where the click placed the caret**, which may be amid a field's text: send `:end` first, or
  leave the click out.
- **`select` clicks the select**: it gets the focus and the events of the mouse beside `input` and `change`.

## 1.0.0 (2026-12-20)

The architecture has settled: the engine is native. Since 0.11.0 the DOM, the style engine, the box layout and almost
every processing model the page runs on moved out of JavaScript into a Rust extension, with V8 linked into it. The
JavaScript left in the gem is the bindings a page's scripts see. What follows is a summary by theme of more than 4,400
commits; see "Upgrading from 0.11" at the end for what an existing suite has to change.

### Installation

- **The gem has a native extension** (`csim_native`, Rust): V8, through [rusty_racer](https://github.com/ursm/rusty_racer)
  linked in as a library, plus the engine. Prebuilt platform gems ship it compiled for `x86_64-linux`,
  `aarch64-linux` and `arm64-darwin`. On any other platform (Intel macOS among them) `bundle install` builds it from
  source, which needs Rust 1.95 or newer (`cargo`), a C++20 compiler (GCC 12+ / Clang 14+) and libclang.
- `rusty_racer` is now a dependency of the gem, pinned to the exact version the extension is built against — nothing to
  add to your Gemfile.
- **fontconfig** is the one system library needed at run time (text is measured from the font files it resolves).
  libvips is no longer needed: images, video frames and canvases are decoded and encoded inside the extension. The
  `ruby-vips`, `brotli` and `uri-idna` dependencies are gone.

### Engine

- **The DOM lives in a Rust arena**, with the JavaScript bindings as thin wrappers over its operations. Node identity,
  attributes, mutation, ranges, selection, editing (`execCommand`, `beforeinput`, design mode), custom elements, shadow
  trees and slots, focus, forms and their submission, dialogs and popovers, drag and drop, and the HTML and XML parsers
  are the engine's.
- **Servo's style engine (stylo) is the only style engine.** Selector matching, the cascade, at-rules, custom properties
  and computed values are stylo's; CSSOM reads and writes the
  sheets it styles with. CSS transitions and animations run on the virtual clock.
- **Capybara's finds are native**: CSS through Servo's `selectors` crate, XPath through a native evaluator, both over
  the arena.

### Layout, text and painting

- **A Rust box layout** (`walk.rs` → `layout.rs`) replaced the JS one: block flow with margin collapsing and floats,
  inline runs, absolute / relative / fixed and shrink-to-fit, **flexbox including `flex-wrap`** and `align-content`,
  grid track sizing, placement and alignment, CSS Tables 3 table layout with anonymous table objects, `display:
  contents`, `aspect-ratio`, size containment, container queries and their units, overflow clipping and scrollable
  overflow, scroll anchoring, and the flat tree across frames. `getBoundingClientRect`, `elementFromPoint`, `offset*` /
  `client*` / `scroll*`, hit testing and `obscured?` all read the one layout, held fixture by fixture to headless
  Chrome's figures.
- **Text is measured, not estimated**: run widths from the font file's own advances and line boxes from its metrics,
  for the face fontconfig resolves each CSS family to; web fonts are downloaded and matched by weight and slant as CSS
  Fonts 4 orders them, with synthesized bold / oblique and `font-variant-caps`.
- **Screenshots** paint the laid-out page natively: colours, rounded borders, images, canvases, video frames and
  posters, text in its measured font, transforms, clipping (`overflow`, `clip`, `clip-path`), and stacking-context paint
  order — the same order hit testing uses.

### Event loop and clock

- **A deterministic HTML event loop** on a **virtual clock**: task queues, microtask checkpoints and spec timer
  ordering, one event loop per agent shared by its window realms, `requestAnimationFrame` and `requestIdleCallback` on
  their own phases. `Date` and `performance.now()` read the virtual clock plus the script time actually spent. Capybara
  polling steps the clock forward; an idle page waiting on a near timer is fast-forwarded to it.
- Script, style sheet, module, font and worker fetches go on in parallel and land **as late as the app took to answer**,
  as in a browser — so a test sees the same loading order a real page does.

### Navigation, windows, frames and origins

- Navigation, session history (one joint history per page and its frames), the document lifecycle (`DOMContentLoaded`, `load`,
  `beforeunload`, `pagehide` / `unload`) and declarative refresh are the engine's.
- **Multi-origin is modelled**: cross-origin frames and windows, the same-origin policy, `postMessage` origins,
  `document.domain`, Origin-Agent-Cluster, cross-origin opener policy and browsing context groups, sandboxing flags,
  storage and Blob URL partitioning by origin.
- `window.open` and `target` follow HTML's window open steps; same-site pop-ups are windows of their opener's isolate.
  An optional pop-up blocker (`popup_blocking: true`) needs transient activation, as browsers do.
- A navigation whose response is not a document is a **download**, saved to `CSIM_DOWNLOADS_DIR` /
  `Capybara.save_path` / `./tmp/downloads`; a PDF opens the built-in PDF viewer.

### Network

- Fetch, XHR, `EventSource`, WebSocket (frames read and written natively) and `importScripts` share one fetch
  pipeline in the engine: CORS, Fetch Metadata (`Sec-Fetch-*`), referrer policy, subresource integrity, the `zstd` /
  `br` / `gzip` content codings, and the RFC 9111 HTTP cache — now one per session, kept across `reset!` as a browser
  profile's is (`page.driver.clear_http_cache` empties it). The cookie store follows RFC 6265bis.
- **No request leaves the process by default.** A request to a host your app does not serve fails as a refused network
  request would; `external_network:` allows all hosts or a list of them.

### Workers and service workers

- Dedicated, shared and module workers run on their own isolates whose clocks follow their window's; a SharedWorker
  connects to the one running at its URL and name.
- **Service workers** moved into the engine: the registry, its jobs (register, update, unregister) and which clients a
  worker controls, Handle Fetch for navigations and subresources, Soft Update, the static router, and a worker's
  lifetime across pages.
- Structured clone and transfer between isolates use V8's serializer, so `undefined`, `Map`, `Set`, `BigInt`, typed
  arrays, `WebAssembly.Module` and cyclic graphs all cross, and transferred buffers move without copying.

### More of the platform

New: Web Locks, CloseWatcher, `document.all` as HTML's `[[IsHTMLDDA]]` object, WebAssembly streaming compilation, Screen
and VisualViewport interfaces, and generated Web IDL interfaces for SVG, the navigator's members, TextMetrics and more.
Moved into the engine and brought closer to their specs: IndexedDB, Geolocation and Permissions, WebAuthn, Web Crypto,
URLPattern, canvas 2D and OffscreenCanvas, and media element resource selection (now with decoded poster and video
frames).

### Driver

- New `Driver.new` options: `touch:`, `autoplay:`, `popup_blocking:`, `external_network:` (alongside `viewport:` and
  `user_agent:`).
- Capybara's driver contract, answered as its other drivers answer it:
  - An invalid CSS or XPath selector raises `Capybara::Simulated::InvalidSelector`, which Capybara retries as it
    retries Selenium's `InvalidSelectorError`.
  - `evaluate_async_script` raises what its script throws synchronously, as `evaluate_script` does, where it
    returned `nil`.
  - `close_window` on the primary window raises `ArgumentError`, as Capybara's Selenium driver does; an unknown handle
    raises `Capybara::WindowError`.
- The Minitest integration's failure screenshot is of the failing page (it was taken after the teardown reset it),
  and trace files are named `<slug>-<digest>.json`, so examples whose titles slug alike keep a file each.
- The Playwright compatibility shim (`page.driver.with_playwright_page`, for suites written against Playwright)
  models `console`, `pageerror` and `dialog` events, `clock.install`, `evaluate` with an argument and
  `expect_download`, and raises `Capybara::NotSupportedByDriverError` for what it does not model (`mouse`,
  `keyboard`, `touchscreen`, …) instead of silently doing nothing.
- Boolean `CSIM_*` switches all read one way: on for `1` / `true` / `on` / `yes`, off for anything else (`CSIM_X=0`
  turns none on). The on-disk V8 snapshot and bytecode caches prune entries unused for 7 days.
- `visible?` is **WebDriver element displayedness**, as Selenium's `isDisplayed` atom computes it.
- `maximize` / `fullscreen` restore the window to the configured `viewport:`.
- `page.driver.grant_permissions` / `clear_permissions` set the clipboard permissions (`clipboard-read` /
  `clipboard-write`); `set_geolocation` sets what `navigator.geolocation` reports.
- Errors your app raises — background requests' included — are re-raised in the test at `visit`, `refresh`, a failing
  `synchronize` and `reset!`, as Capybara does with its server (`Capybara.raise_server_errors`).
- The README documents every user-facing environment variable, the on-disk V8 snapshot and bytecode caches under
  `~/.cache/capybara-simulated` among them.

### Conformance and performance

- Held continuously to a vendored **web-platform-tests** gate, reference tests included, and to the system suites of
  five real apps (Avo, Discourse, Forem, Mastodon, Redmine).
- Measured 2026-12-18 against Chrome 159 on those suites, a whole run takes 0.4–0.5× the browser's wall time on
  Avo, Forem and Redmine, about 0.6× on Discourse and about 0.9× on Mastodon (see the README for what the figures
  include).

### Upgrading from 0.11

- **QuickJS support is removed.** V8 is the only engine: drop `gem 'quickjs'`, the `js_engine:` option of
  `Capybara::Simulated::Driver.new` and `CSIM_JS_ENGINE`. Remove `gem 'rusty_racer'` from your Gemfile too (or let it
  resolve to the version the gem pins).
- **A native extension is built or downloaded at install** (see Installation). CI images for platforms without a
  prebuilt gem need Rust 1.95+ and libclang.
- **fontconfig is required.** `require 'capybara/simulated'` raises where the library is missing, where 0.11 fell back
  to estimating text widths: install it on slim CI images (`libfontconfig1` on Debian / Ubuntu).
- **Errors your app raises now fail the test**, background requests' included, at the next `visit`, `refresh`, failing
  `synchronize` or `reset!` — as Capybara does with a real server. `Capybara.raise_server_errors = false` (or a
  narrower `Capybara.server_errors`) turns it off.
- **External hosts are refused by default.** A page that loaded a CDN script, an embed or a third-party API from the
  network under 0.11 now gets a network error; pass `external_network: true` (or a list of hosts) to restore it.
- **Visibility is WebDriver's.** An element of zero size, one whose `opacity` is 0, or one clipped away by an
  ancestor's `overflow` is not visible to Capybara's finds, as with a real browser's driver. The `:hover` "candidate-chain" fallback is
  gone: content revealed by `:hover` is visible only after `element.hover`.
- **A form with an invalid control is not submitted**, as in a browser: an empty `required` field, a date outside its `min` and
  `max` or a value its `pattern` does not match holds the submit button's click back, where 0.11 sent the form. A test of what
  the server says of such a value needs one the browser lets through, or a `novalidate` form.
- **Every non-document response is a download**, not only a `Content-Disposition: attachment` one: following a link
  to a `text/csv`, an `application/zip` or a binary body with no `Content-Type` saves a file and leaves the page where
  it was, instead of showing the body as the page.
- **The HTTP cache is per session and keeps more across `reset!`**: any response but a page still fresh by its own
  `Cache-Control` / `Expires` is reused, where 0.11 kept only immutable responses, scripts, style sheets and fonts. A
  test whose app serves new bytes at a URL it served as cacheable calls `page.driver.clear_http_cache` (or
  `Capybara::Simulated.clear_http_cache` from a hook).
- Resources load as late as the app took to answer them, and the virtual clock advances by the script time a page
  spends. A test that read the page right after an action, without a Capybara matcher (which waits), may need one.
