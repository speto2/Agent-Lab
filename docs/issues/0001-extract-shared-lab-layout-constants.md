# Issue 0001: Extract shared Lab column and header geometry constants

- **Source:** `src/sim/world.rs` (deleted Excuse comment at `ring_min_lab_size`: `// Side columns at full width: 12 + 122 + pad on the left, 12 + 128 + pad on the right.`)
- **Status:** Resolved (`COL_MARGIN`, `LEFT_COL_MAX_WIDTH`, `RIGHT_COL_MAX_WIDTH`, `LAB_HEADER_HEIGHT` in `src/sim/world.rs`)
- **Category:** Excuse (magic-number duplication)

## Problem

`src/sim/world.rs` hardcodes the same side-column margins, widths, and top header offset across four separate functions:

- `ring_center`: `12.0 + 122.0_f32.min(w * 0.27)`, `w - 12.0 - 128.0_f32.min(w * 0.28)`, `62.0 + notes_offset`
- `ring_min_lab_size`: `12.0 + 122.0 + 12.0 + 128.0`, `62.0 + notes_offset`
- `recommended_lab_size`: `62.0 + notes_offset`
- `compute_lab_stations`: `62.0 + notes_offset`, `122.0_f32.min(w * 0.27)`, `12.0`

Previously, a comment in `ring_min_lab_size` explained the magic numbers instead of sharing named constants, which creates a silent drift risk if any column width or margin changes.

## Proposed Fix

Define shared layout constants at module scope in `src/sim/world.rs` (e.g., `COL_MARGIN`, `LEFT_COL_MAX_WIDTH`, `RIGHT_COL_MAX_WIDTH`, `LAB_HEADER_HEIGHT`) and use them in all four layout functions.
