# Lucide icons

Terminal status (2026-12-10): connected.svg, disconnected.svg and connecting.svg use locally drawn outlines with the same 24×24 canvas, 2px white stroke and theme tinting as the Lucide controls.

Source: https://github.com/lucide-icons/lucide/tree/main/icons (retrieved 2026-10-29).
dbx uses the same Lucide family through `@lucide/vue`.

The original 24×24 viewBox, 2px strokes and path geometry are retained. The only SVG change is replacing `currentColor` with white so egui can tint the rendered image for each theme/state. Icons are embedded and rendered by Rust's egui SVG loader; no Web frontend is used. See LICENSE for Lucide's ISC license and the upstream Feather-derived MIT notice. Distribution scripts include this license.

SFTP uses `folder.svg` and `file.svg`, based on the Lucide/Feather folder and file outlines (https://github.com/feathericons/feather/tree/main/icons). These two assets use equivalent compact path commands, 24×24 viewBox and 2px white strokes for theme tinting. The included Feather MIT notice applies.

Session tree additions (2026-11-06): `folder-open.svg`, `chevron-right.svg`, `chevron-down.svg`, and `grip-vertical.svg` retrieved from https://github.com/lucide-icons/lucide/tree/main/icons. Original geometry retained; only `currentColor` replaced with white for theme tinting. The existing Lucide ISC / Feather MIT notices apply.

Terminal tab controls use Lucide `plus.svg`, `x.svg`, and the existing `chevron-right.svg` from https://github.com/lucide-icons/lucide/tree/main/icons. Plus and X retain the original paths with a white stroke for theme tinting. The existing Lucide ISC / Feather MIT license notices apply.

Command history panel additions (2026-12-08): `history.svg` and `search.svg` retrieved from https://github.com/lucide-icons/lucide/tree/main/icons. Original 24×24 geometry and 2px strokes retained; only `currentColor` replaced with `#ffffff` for runtime theme tinting. The existing Lucide ISC / Feather MIT license notices apply.

Toolbar, quick-bar, split-pane, and semantic session tree additions (2026-12-11): `rotate-cw.svg`, `unplug.svg`, `folder-plus.svg`, `sliders-horizontal.svg`, `square-terminal.svg`, `server.svg`, `network.svg`, `columns-2.svg`, `rows-2.svg`, `copy.svg`, `arrow-up-down.svg`, and `pin.svg` use locally authored 24×24 wireframe outlines with 2px `#ffffff` rounded strokes matching the Lucide geometry convention for native egui theme tinting. The existing Lucide ISC / Feather MIT notices in `LICENSE` remain included with packaged distributions.

Settings & appearance additions (2026-12-12): `palette.svg`, `keyboard.svg`, `check.svg`, and `rotate-ccw.svg` follow the Lucide 24×24 viewBox and 2px `#ffffff` wireframe stroke convention for runtime theme tinting in native Rust/egui controls. The existing Lucide ISC / Feather MIT notices in `LICENSE` apply.

Data encryption & vault unlock additions (2026-12-19): `shield-check.svg`, `key-round.svg`, `lock.svg`, `usb.svg`, `hard-drive-download.svg`, and `hard-drive-upload.svg` retrieved from https://github.com/lucide-icons/lucide/tree/main/icons. Original 24×24 viewBox, 2px strokes, and path geometry are retained; only `currentColor` is replaced with `#ffffff` so native egui controls can tint each icon to the active theme and widget state. The existing Lucide ISC / Feather MIT notices in `LICENSE` apply.
