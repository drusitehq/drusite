# The canvas

A **canvas** is a page you draw on instead of typing down: an endless board you pan and zoom,
with sticky notes, text, shapes, connectors, ink, images, frames and cards of other pages.

- Make one with **Canvas** in the [New page](pages.md#making-a-page) dialog (at the top level or
  inside a page), or **Canvas** in a page's `/` menu, which makes a canvas inside the page and
  shows it there.
- A canvas has a title, an icon, [tags](pages.md#tags) and history like any page.
- Making a canvas needs a 0.1 server or newer; on an older one, the app says why.

## Tools

| Tool | Key | |
|---|---|---|
| Select | V | Click, shift-click to add, drag on the board to select an area. Handles resize and rotate. Shapes snap to each other's edges and centres; hold ⌘ (Ctrl) not to snap. |
| Hand | H, or hold Space | Drag to pan |
| Sticky note | N | Click to place one and start typing. Tab makes the next one beside it. |
| Text | T | Click to type; drag to set the width it wraps at |
| Shape | R rectangle, O ellipse, D diamond; triangle | Drag to draw; type with a shape selected to label it |
| Connector | A | Drag from one shape to another; the line follows them. Straight or elbow, with arrowheads and a label. See [Connecting shapes](#connecting-shapes). |
| Line | L | A free line or arrow |
| Pen | P; ⇧P highlighter | Freehand ink, pressure-sensitive with a pen, and a highlighter |
| Eraser | E | Deletes whole strokes |
| Frame | F | A named area; what's inside moves with it. Double-click to rename. |
| Page | | A card showing another page; double-click to open it |
| Image | | Pick a file, or drop or paste one onto the board |

With something selected, a style bar sets its colour, fill, stroke, font size and alignment, and
its "…" menu brings it forward or back, groups, locks, duplicates, exports as PNG or deletes. Copy
and paste work between canvases and between devices; pasting plain text makes a note per
paragraph.

Zoom from 10% to 800%: ⌘+ and ⌘−, ⌘0 for 100%, ⇧1 to fit everything, ⇧2 to fit the selection.
The board's "…" menu opens the **Frames** panel, the canvas's outline, and exports the board
(**Export as SVG**, **Export as PNG**).

## Connecting shapes

- **The arrows round a selected shape** add the next one: click an arrow for a copy of the shape
  that way, joined to it by a connector, ready to type in. Rest on an arrow (or press and hold it
  on a touch screen) to pick another shape to add instead. **Alt and an arrow key** does the same
  from the keyboard. A copy goes past anything already beside the shape.
- **Drag an arrow** to another shape to connect the two, or to an empty spot to pick a shape to
  put there.
- **Where a connector meets a shape**: dropped on the shape itself, its end floats, meeting the
  shape's outline on the side facing the other end, and turning as either shape moves. While an
  end is over a shape, its connection points show (the middles of its sides and its corners, on
  an ellipse, diamond or triangle its own outline); drop on one, lit as it's in reach, and the end
  stays at that point.
- **Move an end** by its handle, to another point, another shape, or off onto the shape to float
  again. Dragging a connector by its line moves it, letting go of its shapes.

## In pages, and pages in it

- A canvas in a page shows a live preview of the whole board or one frame. Click it to open the
  canvas. Scrolling over it scrolls the page.
- A page card on the board shows the page's icon, title and its first blocks. A database shows
  its title and row count.
- A card or preview of a page the reader can't see shows "No access".

## Phones, touch and pens

Pinch to zoom and two fingers to pan; the toolbar sits at the bottom. On phones the board fills
the space between the top bar and the tab bar.

Once a pen has touched the board, the pen draws whichever tool is chosen (the Eraser still
erases, and with Select it draws only where there's no shape), and a finger pans, except with
Select. The board's "…" menu switches between **Fingers pan, pen draws** and
**Fingers draw too**, and this device remembers which.

## Sharing, history and publishing

Two people drawing on one canvas see each other's changes live, and both keep what they did.
A canvas's history shows what was added, changed and removed in each version. A published canvas
page shows its board; a canvas inside a published page doesn't show.
