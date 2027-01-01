# R36Tools — Design Bible

- **Version:** 1.1
- **Date:** 2026-12-25 (updated 2027-01-01)
- **Status:** Baseline for review and implementation
- **Product:** R36Tools
- **Related documents:** `.docs/specs/2026-12-25-r36tools-design.md`, `.docs/plans/2026-12-25-r36tools-plan-1-detection-and-scanning.md`
- **Design direction:** Workshop bench ("Bench & Shell")
- **Interface language:** English

This is the single source of truth for the visual identity, interface language, interaction
patterns, and UI quality bar of R36Tools. If implementation and this document disagree, stop
and resolve the discrepancy before merging UI work.

Normative words: **MUST**, **SHOULD**, and **MAY** follow RFC 2119 semantics.

## Contents

1. [Brand foundation](#1-brand-foundation)
2. [Visual identity](#2-visual-identity)
3. [Layout system](#3-layout-system)
4. [Component library](#4-component-library)
5. [Screen blueprints](#5-screen-blueprints)
6. [Interaction patterns and flows](#6-interaction-patterns-and-flows)
7. [Voice, content, and data formatting](#7-voice-content-and-data-formatting)
8. [Accessibility and inclusive design](#8-accessibility-and-inclusive-design)
9. [Implementation guide](#9-implementation-guide)
10. [Governance, traceability, and review](#10-governance-traceability-and-review)

---

## 1. Brand foundation

### 1.1 What R36Tools is

R36Tools is a Linux desktop utility for people who keep a library of ROMs, BIOS files, and
emulators on SD cards for R36-family handhelds (R36S, R36H, R36 Max, and compatible RK3326
devices). It is a workbench tool, not a game launcher and not a storefront. Its promise is
confidence: know what is on the card, change it safely, and be able to undo it.

**Primary audience**

- Retro handheld owners who move SD cards between devices and a PC.
- Tinkerers who manage several cards, operating systems, and ROM sets.
- People who value clear diagnostics and reversible actions over flashy presentation.

**Product personality**

- **Precise**, like a good bench instrument: the numbers are readable and the state is explicit.
- **Calm**, like a tidy work surface: no noise, no urgency, no decoration without a job.
- **Tactile**, like a translucent handheld shell: warm accents, hardware references, physical
  metaphors used with restraint.
- **Protective**, like a labelled storage drawer: read-only modes, plans, trash, and undo are
  first-class citizens.

**We are not**

- A retro arcade cabinet or a pixel-art pastiche.
- A gaming storefront with promotional gradients.
- A generic enterprise admin dashboard with blue cards on grey.
- A wizard that hides what will happen to the SD card.

### 1.2 Design concept: Bench & Shell

The visual language borrows from three physical references found around an R36 workbench:

1. **Translucent and smoky handheld shells** — layered charcoal surfaces that feel like
   smoked polycarbonate, not flat black.
2. **Silkscreen legends and PCB test pads** — small technical labels, reference designators,
   circular probe points, and trace lines used as real navigation and state devices.
3. **SD card labels and bench instruments** — high-visibility accent colours, segmented
   meters, write-protect cues, and numbered readouts.

The result is a dark, dense desktop interface with cool graphite surfaces, warm silkscreen
text, and a single amber signal colour for action and focus. Colour is instrumentation, not
decoration.

### 1.3 Design principles

1. **State before action.** The user must always see which card is selected, which profile
   was detected, whether access is read-only, and whether a write is planned. State is
   visible before controls that can change it.
2. **Colour is signal.** Amber marks the active path and focus. Teal confirms health. Yellow
   warns. Coral destroys or reports failure. Blue explains. If a colour does not change a
   decision, it does not belong.
3. **Density with air.** Desktop users scan hundreds of ROMs, but dense does not mean cramped.
   Use a 4 px grid, strong alignment, and clear type hierarchy rather than boxes inside boxes.
4. **Hardware references, not cosplay.** Test pads, chamfered corners, reference labels, and
   trace lines are structural devices. No fake screws, fake LEDs blinking for ambience, or
   pixel fonts.
5. **Safe by default.** Destructive controls are never the default focus. Reversible actions
   use the word "Trash" and show a restore path. Irreversible actions require reinforced
   confirmation. Privilege elevation is handed to the operating system, never imitated.
6. **Calm motion.** Motion explains causality or progress and then gets out of the way. No
   bounce, parallax, or ambient animation.
7. **One memorable device.** The test-pad navigation rail is the signature element. Everything
   around it stays disciplined so the rail remains legible as the product's identity.

### 1.4 Brand voice in one line

Speak like a skilled bench technician: direct, specific, calm, and never impressed with
itself. Say what happened, what happens next, and how to reverse it.

---

## 2. Visual identity

### 2.1 Logo and app icon

#### The mark — "Probe Card"

The R36Tools mark combines an SD card silhouette with one bench probe point.

- **Form:** a vertical SD card silhouette with a clipped top-left corner, three short contact
  bars along the top edge, and a single circular probe pad in the lower-right quadrant
  connected to the middle contact by a 45° trace.
- **Geometry:** built on a 24 × 24 grid. Card body spans `x=5..19`, `y=3..21`; the top-left
  corner is clipped 3 units at 45° (path `M5 6 L8 3 H19 V21 H5 Z`). Three contacts of `2 × 1.5`
  units with 1.5-unit gaps sit along the top inside edge at `y=4.5..6`, spanning `x=9..11`,
  `12.5..14.5`, and `16..18`. The probe pad has a 2-unit radius, centred at `(16, 16)`. A
  1.5-unit trace leaves the middle contact at `(13.5, 6)`, runs vertically down the centreline
  to `(13.5, 13.5)`, then turns 45° to meet the pad centre at `(16, 16)`.
- **Construction:** flat fills only. No gradients, bevels, shadows, or 3D effects.
- **Primary colourway:** Smoke Shell background, Silkscreen card body, Bench Void contacts,
  Probe Amber probe pad and trace.
- **Compact variant (16–32 px):** omit the trace and reduce contacts to two bars; keep the
  clipped corner and amber pad so the mark remains recognisable in a dock.
- **Monochrome variant:** single Silkscreen or single Graphite Ink fill; used for packaging,
  documentation stamps, and one-colour prints.

#### Wordmark and lockups

- The product name is always written **R36Tools** — one word, no space, capital R, digits 3
  and 6, capital T.
- **Horizontal lockup:** Probe Card mark at 32 px, 12 px gap, wordmark at cap height 22 px.
  Wordmark is set in Saira Condensed 700: `R36` in Silkscreen, `TOOLS` in Azeret Mono 500 with
  `0.16em` tracking, baseline-aligned. No space separates the two parts; the visual gap must
  not read as a word break.
- **Stacked lockup:** mark above wordmark, centred; used only for splash/About screens.
- **App icon:** 1024 × 1024 master on a 224 px safe-area grid. Background is Smoke Shell with
  a 1.5% inset Silkscreen 2 px keyline; card body Silkscreen; pad and trace Probe Amber. At
  sizes below 32 px, use the compact variant. Export PNGs at 16, 24, 32, 48, 64, 128, 256, and
  512 px plus the Tauri icon set.

#### Clear space, minimum size, and misuse

- Clear space around the mark: `25%` of mark width on all sides.
- Minimum mark size: 16 px for the compact variant, 24 px for the full mark.
- Minimum wordmark size: 96 px wide; below that, use the icon alone.
- **Do not:** rotate, outline, stretch, recolour the mark with gradients, place it on busy
  photography, replace the amber probe with another semantic colour, or recreate operating
  system logos next to it. OS profiles use text monograms, not third-party marks.
- **Do not** mimic the mark or typography for OS profile badges; profiles must read as data,
  not as co-branding.

### 2.2 Colour system

The palette is built as primitives first and semantic tokens second. Components MUST use
semantic tokens; raw hex values belong only in the token definitions.

#### Primitive palette — dark (default)

| Token | Name | Hex | Role |
|---|---|---|---|
| `--r36-void` | Bench Void | `#0B1113` | App canvas, deepest inset |
| `--r36-shell-900` | Smoke Shell | `#121B1E` | Primary surface |
| `--r36-shell-800` | Raised Shell | `#182529` | Raised surface, table header |
| `--r36-shell-700` | Hover Shell | `#203237` | Hover surface, selected control |
| `--r36-line-700` | Trace Line | `#2E444A` | Subtle borders and dividers |
| `--r36-line-500` | Strong Trace | `#5B7880` | Input borders, strong dividers |
| `--r36-silk` | Silkscreen | `#F2EFE5` | Primary text and key legends |
| `--r36-steel-400` | Legend Steel | `#A8B7B9` | Secondary text |
| `--r36-steel-500` | Dim Legend | `#7F9194` | Tertiary text, inactive labels |
| `--r36-amber` | Probe Amber | `#FFB23F` | Primary action, focus, active path |
| `--r36-teal` | Solder Teal | `#4BD9B8` | Success, verified, healthy |
| `--r36-coral` | Flux Coral | `#FF7364` | Danger, destructive, error |
| `--r36-blue` | Logic Blue | `#7DB7FF` | Information, links, read-only cues |
| `--r36-yellow` | Label Yellow | `#F2D35B` | Warning, attention, missing items |
| `--r36-accent-ink` | Accent Ink | `#101719` | Text/icons on amber, teal, blue fills |

#### Primitive palette — light

| Token | Name | Hex | Role |
|---|---|---|---|
| `--r36-paper-100` | Bench Paper | `#E9EEEA` | App canvas |
| `--r36-paper-50` | Soft Paper | `#F7F9F5` | Primary surface |
| `--r36-paper-0` | Raised Paper | `#FFFFFF` | Raised surface |
| `--r36-paper-hover` | Hover Paper | `#EDF3EF` | Hover surface |
| `--r36-paper-line` | Trace on Paper | `#C3D0CC` | Subtle borders |
| `--r36-paper-line-strong` | Strong Trace on Paper | `#708A86` | Input borders, strong dividers |
| `--r36-graphite-900` | Graphite Ink | `#0E191B` | Primary text |
| `--r36-graphite-600` | Muted Ink | `#445A5E` | Secondary text |
| `--r36-graphite-500` | Dim Ink | `#52676A` | Tertiary text |
| `--r36-amber-ink` | Amber Ink | `#8A5200` | Amber text, icons, focus |
| `--r36-teal-ink` | Teal Ink | `#116F5E` | Success text and icons |
| `--r36-coral-ink` | Coral Ink | `#B43026` | Danger text and icons |
| `--r36-blue-ink` | Blue Ink | `#1F5EBB` | Information text and icons |
| `--r36-yellow-ink` | Yellow Ink | `#7A5900` | Warning text and icons |

Light theme keeps the Probe Amber fill for primary buttons with `#0E191B` text; text and icon
usages switch to the `-ink` variants to preserve contrast.

#### Semantic colour mapping

| Semantic token | Dark value | Light value | Meaning |
|---|---|---|---|
| `--color-bg-canvas` | `#0B1113` | `#E9EEEA` | Application background |
| `--color-bg-surface` | `#121B1E` | `#F7F9F5` | Cards, panels, tables |
| `--color-bg-raised` | `#182529` | `#FFFFFF` | Dialogs, popovers, sticky headers |
| `--color-bg-hover` | `#203237` | `#EDF3EF` | Hovered rows/controls |
| `--color-bg-inset` | `#0E1618` | `#DFE7E2` | Wells, code/read-only fields |
| `--color-border-subtle` | `#2E444A` | `#C3D0CC` | Dividers, card borders |
| `--color-border-strong` | `#5B7880` | `#708A86` | Inputs, focusable containers |
| `--color-text-primary` | `#F2EFE5` | `#0E191B` | Primary text |
| `--color-text-secondary` | `#A8B7B9` | `#445A5E` | Secondary text |
| `--color-text-tertiary` | `#7F9194` | `#52676A` | Metadata, hints |
| `--color-action-bg` | `#FFB23F` | `#FFB23F` | Primary button fill |
| `--color-action-bg-hover` | `#FFC15A` | `#FFBE58` | Primary button hover |
| `--color-action-bg-pressed` | `#E39B2E` | `#EFA032` | Primary button pressed |
| `--color-action-text` | `#101719` | `#0E191B` | Text on primary fill |
| `--color-danger-fill` | `#FF7364` | `#B43026` | Solid destructive button fill |
| `--color-danger-fill-hover` | `#FF8678` | `#9E2A22` | Destructive button hover |
| `--color-danger-fill-pressed` | `#E35E52` | `#8C241C` | Destructive button pressed |
| `--color-danger-on-fill` | `#101719` | `#FFFFFF` | Text on destructive fill |
| `--color-accent-text` | `#FFB23F` | `#8A5200` | Active labels, text links on accent |
| `--color-focus` | `#FFB23F` | `#8A5200` | Focus ring |
| `--color-success` | `#4BD9B8` | `#116F5E` | Success icon/text |
| `--color-success-bg` | `rgba(75,217,184,0.12)` | `rgba(17,111,94,0.10)` | Success tint |
| `--color-warning` | `#F2D35B` | `#7A5900` | Warning icon/text |
| `--color-warning-bg` | `rgba(242,211,91,0.12)` | `rgba(122,89,0,0.10)` | Warning tint |
| `--color-danger` | `#FF7364` | `#B43026` | Danger icon/text |
| `--color-danger-bg` | `rgba(255,115,100,0.12)` | `rgba(180,48,38,0.10)` | Danger tint |
| `--color-info` | `#7DB7FF` | `#1F5EBB` | Information icon/text |
| `--color-info-bg` | `rgba(125,183,255,0.12)` | `rgba(31,94,187,0.10)` | Information tint |
| `--color-selection-bg` | `rgba(255,178,63,0.12)` | `rgba(138,82,0,0.10)` | Selected row/control tint |
| `--color-selection-rule` | `#FFB23F` | `#8A5200` | Selected row leading rule |
| `--color-overlay` | `rgba(5,9,10,0.72)` | `rgba(14,25,27,0.42)` | Modal backdrop |

#### Colour usage rules

- **Amber is scarce.** Use it for the primary action, active navigation, focus ring, selected
  row rule, and the probe mark. A screen SHOULD have at most one solid amber primary button.
- **Teal confirms, never decorates.** Use for present BIOS, mounted/connected states, verified
  checksums, and successful completion.
- **Yellow warns, coral stops.** Missing required BIOS and incomplete ROMs are warnings
  (yellow); an action that cannot be undone, a failed operation, or a destructive button is
  coral.
- **Blue explains.** Read-only mode, informational callouts, and help links use blue. Blue is
  not a general selection colour.
- **Neutral by default.** Surfaces, borders, and text make up most of the interface. Avoid
  coloured panels except translucent status tints.
- **Never colour alone.** Every status includes an icon or text label, or both. See §8.

#### Contrast verification

All text/background pairs below meet WCAG 2.2 AA for normal text (≥ 4.5:1) or large text
(≥ 3:1). Ratios are calculated from the hex values above.

| Pair | Dark ratio | Light ratio |
|---|---:|---:|
| Primary text on surface | 15.20:1 | 16.89:1 |
| Secondary text on surface | 8.44:1 | 6.91:1 |
| Tertiary text on surface | 5.31:1 | 5.65:1 |
| Primary text on canvas | 16.54:1 | 15.24:1 |
| Accent text (`Probe Amber` / `Amber Ink`) on surface | 9.73:1 | 6.03:1 |
| Success on surface | 9.92:1 | 5.73:1 |
| Warning on surface | 11.86:1 | 6.09:1 |
| Danger on surface | 6.57:1 | 5.85:1 |
| Info on surface | 8.40:1 | 5.87:1 |
| Action text on primary button fill | 10.09:1 | 9.96:1 |
| Text on destructive button fill (`--color-danger-on-fill`) | 6.81:1 | 6.19:1 |
| Strong border on raised surface (non-text UI) | 3.33:1 | 3.70:1 |
| Strong border on canvas (non-text UI) | 4.03:1 | 3.15:1 |

- Do not use text smaller than 13 px in `--color-text-tertiary`.
- Disabled controls use `--color-text-tertiary` on their surface and a subtle border where
  applicable; they are not dimmed with low opacity. Pair every disabled state with an
  explanation elsewhere in the interface when the reason is not obvious.
- Placeholder text uses `--color-text-tertiary`; placeholders never replace a visible label.

### 2.3 Typography

#### Typefaces

| Role | Family | Weights | Source | Rationale |
|---|---|---|---|---|
| Display / headings | **Saira Condensed** | 600, 700 | Google Fonts, SIL OFL 1.1 | Condensed industrial forms echo silkscreen legends and instrument labels without becoming a pixel font. |
| Body / UI | **Instrument Sans** | 400, 500, 600 | Google Fonts, SIL OFL 1.1 | Compact, slightly irregular grotesque with excellent dense-text readability. |
| Data / labels | **Azeret Mono** | 400, 500, 600 | Google Fonts, SIL OFL 1.1 | Squarish monospace with distinct numerals; used for paths, sizes, hashes, shortcuts, and reference labels. |

Bundle WOFF2 files locally in the application. The app MUST NOT fetch fonts from the network
at runtime. Include the OFL licence files with the font assets. Use `font-display: swap` and
preload the two most-used weights (Instrument Sans 400/600) to avoid layout flash.

Fallback stacks:

```css
--font-display: "Saira Condensed", "Arial Narrow", "Liberation Sans Narrow", sans-serif;
--font-body: "Instrument Sans", "Noto Sans", "Liberation Sans", "Segoe UI", sans-serif;
--font-mono: "Azeret Mono", "Noto Sans Mono", "DejaVu Sans Mono", monospace;
```

ROM titles and file names may contain non-Latin scripts. Keep broad system fallbacks (for
example `"Noto Sans CJK JP"`, `"Noto Sans Arabic"`) at the end of the body/mono stacks so user
content never renders as tofu.

#### Type scale

| Style | Family / weight | Size / line-height | Tracking | Use |
|---|---|---|---|---|
| `display-xl` | Saira Condensed 700 | 36 / 40 px | `0.00em` | Screen hero title, About product name |
| `display-l` | Saira Condensed 700 | 28 / 32 px | `0.00em` | Page title in app header |
| `heading-1` | Saira Condensed 600 | 22 / 26 px | `0.01em` | Section titles inside a page |
| `heading-2` | Saira Condensed 600 | 18 / 22 px | `0.01em` | Panel and dialog titles |
| `heading-3` | Instrument Sans 600 | 16 / 22 px | `0.00em` | Card titles, group headings |
| `body` | Instrument Sans 400 | 14 / 20 px | `0.00em` | Standard prose, controls |
| `body-strong` | Instrument Sans 600 | 14 / 20 px | `0.00em` | Emphasis, control labels |
| `small` | Instrument Sans 400 | 13 / 18 px | `0.00em` | Helper text, table cells |
| `caption` | Instrument Sans 400 | 12 / 16 px | `0.00em` | Metadata, footnotes |
| `button` | Instrument Sans 600 | 13 / 16 px | `0.01em` | Buttons, tabs, menu items |
| `data` | Azeret Mono 400 | 13 / 18 px | `0.00em` | Table numerics, paths, hashes |
| `data-strong` | Azeret Mono 500 | 13 / 18 px | `0.00em` | Device paths, identifiers |
| `micro` | Azeret Mono 500 | 11 / 14 px | `0.08em` | Reference labels (`VOL 01`, `SYS GBA`), eyebrows |

Rules:

- Use **sentence case** for headings, labels, buttons, chips, and prose. Uppercase is reserved
  for `micro` reference labels, monograms (`ARK`, `EMU`), and keyboard shortcut hints.
- Use `font-variant-numeric: tabular-nums` for all numbers that align in columns.
- Do not set body copy in Saira Condensed; it is a display face only.
- Do not letter-space body copy. Tracking above is deliberate and limited to the micro style
  and the `TOOLS` wordmark.
- Never go below 11 px in the interface; 11 px is only for short, non-essential micro labels.
  All other text is 12 px or larger.
- At 200% zoom text MUST reflow without clipping. Use `rem` for type where practical (base
  `1rem = 16px`).

### 2.4 Graphic devices and texture

These devices encode structure; they are never wallpaper.

1. **Test-pad rail (signature).** A 76 px vertical rail on the left of the app with five
   circular pads connected by a 1 px trace. Each pad is a primary destination. Active pad is
   filled Probe Amber with a 4 px translucent amber halo; inactive pads are outlined and use
   Legend Steel icons. Labels are `micro` 11 px beneath each pad. This is the one element users
   should remember.
2. **Chamfered corner.** Primary panels, cards, dialogs, and the operation plan sheet cut the
   top-right corner at 45°: 8 px on cards and 12 px on dialogs. Do not chamfer inputs, buttons,
   chips, or table rows. If `clip-path` is unsupported, fall back to a 6 px radius; content
   padding MUST keep text clear of the cut.
3. **Reference designators.** Short mono labels identify real entities: `VOL 01` for a mounted
   volume, `SYS GBA` for a system row, `OP 0042` for an operation, `RO` for read-only. They
   appear as eyebrows above titles or as small tags. Never generate decorative numbers or fake
   codes.
4. **Trace rules.** Section dividers are 1 px `--color-border-subtle` lines. A divider inside
   an active section may carry a 16 px amber segment at its left edge. Calibration tick marks
   are permitted only on meters (capacity, progress, confidence) where they indicate scale.
5. **Solder-mask dot grid.** A 16 px dot grid at 4% opacity may appear behind empty-state
   illustrations, the About screen, and the test-pad rail header. Do not place it behind dense
   data or forms.
6. **Write-protect cue.** Read-only state uses a lock icon plus the text `Read-only` in a
   neutral outlined chip. The `RO` micro label may repeat this in the status bar. Never use a
   red light for read-only; red is reserved for errors and destruction.

Avoid gradients, glassmorphism, coloured glows, neon outlines, drop shadows on ordinary cards,
and decorative scanlines. The only ambient texture allowed is the restrained dot grid above.

### 2.5 Iconography

- **Style:** custom outlined line icons, 24 × 24 grid, 1.5 px stroke, 2 px corner radius,
  squared-off terminals that echo the chamfered panels. No filled icons except the active
  navigation pad and small status glyphs where a solid shape improves recognition.
- **Sizes:** 16 px inline, 20 px buttons and navigation, 24 px empty states and headers. Draw at
  24 px and align strokes to the pixel grid at 16/20 px.
- **Colour:** inherit `currentColor`; never hard-code palette hex values in SVG files.
- **Accessibility:** decorative icons use `aria-hidden="true"`. Icon-only buttons MUST have an
  accessible name via `aria-label` and a visible tooltip. Icons never appear alone as the only
  indicator of status; pair with a text label or an accessible description.
- **Catalog (v1 minimum):**
  - Navigation: `devices` (SD card/device), `library` (grid/rows), `queue` (stacked bars),
    `history` (clock arrow), `settings` (sliders).
  - Actions: `scan`, `find`, `refresh`, `add`, `trash`, `restore`, `undo`, `play`/`run`,
    `copy`, `open`, `close`, `check`, `alert`, `info`, `lock`, `unlock`, `download` (for local
    artwork only, never BIOS), `folder`, `file`, `chevron`, `more`.
  - Domain: `rom` (cartridge/disk), `bios` (chip), `emulator` (controller), `profile`
    (ID card), `capacity` (segmented card), `hash` (fingerprint), `disc`, `sd-card`,
    `volume`, `partition`, `backup`, `flash`, `verify`, `erase`.
  - Do not use emoji anywhere in product UI or documentation UI examples.
- OS profiles use **text monograms**, not third-party logos: ArkOS `ARK`, EmuELEC `EMU`, muOS
  `MUO`, Batocera `BAT`, Knulli `KNU`, set in Azeret Mono 500 at 10 px inside a 24 px rounded
  square tile with a neutral border. The full OS name always appears beside the monogram.

### 2.6 Motion

Motion is mechanical and brief. It clarifies a change of state; it never performs.

| Token | Value | Use |
|---|---|---|
| `--motion-instant` | `80ms` | Press feedback, checkbox check |
| `--motion-fast` | `140ms` | Hover, colour, border, focus transitions |
| `--motion-base` | `200ms` | Drawer/panel reveal, toast enter |
| `--motion-slow` | `280ms` | Modal enter/exit only |
| `--ease-standard` | `cubic-bezier(0.2, 0.7, 0.2, 1)` | Most transitions |
| `--ease-exit` | `cubic-bezier(0.4, 0, 1, 1)` | Dismissal and exit |
| `--motion-progress` | `1200ms linear infinite` | Indeterminate progress sweep only |

- **Signature motion — probe contact:** when a navigation pad becomes active, its amber fill
  settles in `140ms` and a 4 px halo fades from 0% to 18% opacity. No bounce, no scaling above
  1.02.
- **Hover:** change surface, border, or text colour only. Do not scale buttons or cards.
- **Dialogs:** fade backdrop over `140ms`, translate the dialog 8 px upward into place over
  `200ms`. Exit over `140ms` without bounce.
- **Progress:** determinate bars update smoothly from real progress; never animate a fake
  percentage. Indeterminate work uses a single 24 px wide highlight sweeping left-to-right.
- **Reduced motion:** under `prefers-reduced-motion: reduce`, all durations collapse to `0ms`,
  the indeterminate sweep becomes a static striped or outlined bar with the live-region text
  "Working…", and no view transitions play. This is mandatory.
- No sound effects. System notifications, if added later, must be opt-in and respect the
  desktop environment.

---

## 3. Layout system

### 3.1 Grid, spacing, shape, and elevation

**Base unit:** 4 px. Spacing tokens: `2, 4, 8, 12, 16, 20, 24, 32, 40, 48, 64` px. Component
padding uses 8/12/16 px; section gaps use 24/32 px; page padding is 32 px horizontal and 24 px
vertical on standard windows, 20 px on compact windows.

**Grid:** 12 columns inside the content area, 24 px gutter on standard windows and 16 px on
compact windows. Tables, toolbars, and detail panes align to this grid, but data tables may
span the full content width. Raw content columns SHOULD target 72–80 characters for prose,
while data tables and file lists use the full width.

**Shape**

| Token | Value | Use |
|---|---|---|
| `--radius-xs` | `2px` | Chips, tags, keyboard hints, inline code |
| `--radius-sm` | `4px` | Inputs, buttons, segmented controls, checkboxes |
| `--radius-md` | `6px` | Popovers, tooltips, small overlays |
| `--radius-lg` | `8px` | Toast, menu |
| `--chamfer-sm` | `8px` | Card/panel top-right chamfer |
| `--chamfer-lg` | `12px` | Dialog/sheet top-right chamfer |

Do not round cards above 8 px. Do not use pill shapes except status chips and count badges,
where a capsule reinforces scanning. The chamfer is always on the top-right corner so it
becomes a consistent product signature.

**Elevation**

- Flat surfaces are separated by `1 px` borders and surface steps, not shadows.
- Modal overlay uses `--color-overlay` plus `--shadow-float`:
  `0 16px 40px rgba(0,0,0,0.45), 0 0 0 1px var(--color-border-subtle)` in dark; in light,
  `0 16px 40px rgba(14,25,27,0.16), 0 0 0 1px var(--color-border-subtle)`.
- Toasts and popovers use the same shadow at smaller blur (`0 8px 24px`) and `--color-bg-raised`.
- No inner shadows, glossy highlights, or gradients.

**Density**

- Default density is comfortable: table rows `32px`, buttons `32px`, inputs `32px`, toolbar
  height `48px`.
- Compact density is available in Settings (table rows `28px`, control height `28px`) for users
  with large libraries. Never compress below 28 px hit targets in compact mode; primary
  controls remain 32 px.
- Primary button height `40px` only in dialogs and empty states, where it anchors the action.
- Minimum interactive target is `24 × 24 px` (WCAG 2.2 AA), but the default targets are `32 ×
  32 px`; icon-only toolbar buttons MUST have at least a 32 px hit area.

### 3.2 Application shell

The application uses the Linux window manager's native title bar in v1. Inside the window, the
shell has five regions:

1. **App header** — `52px` high, full width above the rail and content. Left: current page
   title in `display-l`, optional parent context. Right: helper status, current device
   context chip, and a `Ctrl+K` command button.
2. **Test-pad rail** — `76px` wide, full height below the header. Top: Probe Card mark
   (`32px`). Navigation pads for Devices, Library, Queue, History, Settings. Bottom: small
   `RO` indicator when the active device is read-only, plus a help button.
3. **Content area** — fills remaining width. Each page starts with a `Page header` (see §3.3)
   and scrolls vertically. Content is never nested in more than two surface levels.
4. **Detail pane** — optional `360px` (standard) or `400px` (wide) right pane inside content
   for selected records. On compact windows it becomes an overlay sheet from the right.
5. **Status bar** — `28px` high, full width at the bottom, `micro` type. Left: helper state
   (`Helper ready`, `Authorization required`, `Helper unavailable`) and mount state. Centre:
   active task summary, if any. Right: app version and current read-only indicator. The status
   bar is informational; actions live in the relevant view.

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│  [native Linux title bar — R36Tools]                                         │
├──────────────────────────────────────────────────────────────────────────────┤
│  Library · ArkOS                              Helper ready   [Ctrl+K Search] │
├──────┬───────────────────────────────────────────────────────────────────────┤
│  ▣   │  DEVICE / VOL 01                                    [Scan] [More ▾]   │
│ Dev  │  ArkOS on /dev/sdb1                              [Read-only] [High]   │
│      │  ┌──────────────┬─────────────────────────────────┬────────────────┐ │
│  ◉   │  │ Systems      │ ROMs                            │ Detail         │ │
│ Lib  │  │ All    14,208│ ┌─────────────────────────────┐ │ game           │ │
│      │  │ GBA     1,204│ │ Name            Format Size │ │ ...            │ │
│  ○   │  │ PSX       312│ │ ...                         │ │                │ │
│ Queue│  │ SNES    2,331│ │                             │ │                │ │
│      │  │              │ └─────────────────────────────┘ │                │ │
│  ○   │  │              │                                 │                │ │
│ Hist │  └──────────────┴─────────────────────────────────┴────────────────┘ │
│      │                                                                       │
│  ○   │                                                                       │
│ Set  │                                                                       │
├──────┴───────────────────────────────────────────────────────────────────────┤
│  ● Helper ready · ● Read-only · Queue idle                          v0.1.0   │
└──────────────────────────────────────────────────────────────────────────────┘
```

**Window sizing**

- Default: `1280 × 800` px.
- Minimum: `960 × 640` px at 100% zoom. The window manager should enforce this minimum.
- Zoom reflow: when 200% zoom reduces the CSS viewport below 960 px, use the compact
  reflow rules in §8.2 so text is never clipped and the page itself does not require
  horizontal scrolling; data tables and long mono values may scroll inside their own
  containers.
- Wide (`≥ 1440px`): content max-width is `1440px` and left-aligned inside the remaining area
  with responsive margins; detail pane expands to `400px`. Do not stretch prose beyond 80
  characters.
- Standard (`960–1439px`): detail pane is `360px`; at `< 1120px` it overlays as a right sheet
  and tables hide the `Files` and `Status` labels behind icon+tooltip where necessary.
- At 200% zoom, controls retain their labels, toolbars wrap, and data tables scroll inside
  their own containers. Focused controls remain fully visible when tabbing; no page-level
  horizontal scroll is required to reach an action.

### 3.3 Page structure

Every top-level page uses the same header anatomy so users can move between views without
re-learning the hierarchy.

```text
┌─ PAGE HEADER ───────────────────────────────────────────────────────────────┐
│  MICRO EYEBROW (device/system context)                                      │
│  Page title (display-l)                        [Secondary action] [Primary] │
│  One-line context or metadata (caption, secondary)                          │
└──────────────────────────────────────────────────────────────────────────────┘
```

- **Eyebrow:** `micro` uppercase, e.g. `DEVICE / VOL 01`, `SYS GBA / 1,204 ROMS`. Use only
  when there is real hierarchy; never decorate a page with a fake index.
- **Title:** a clear noun phrase in sentence case: `Devices`, `Library`, `Queue`, `History and
  trash`, `Settings`. Device/profile names may appear as a subtitle, not as the page title.
- **Metadata:** max one line at 1280 px; wraps to two lines at narrower widths. Shows profile,
  confidence, read-only status, and volume.
- **Actions:** primary action right-aligned; secondary actions immediately to its left;
  destructive actions never placed next to the primary in the page header without a separator
  and confirmation.
- **Sticky behaviour:** the page header stays visible while the content scrolls only on the
  Library page; on other pages it scrolls away to preserve vertical space.

**Master–detail pattern**

- A master list (systems, ROMs, operations, history entries) occupies the left/centre; the
  detail pane shows the selected item.
- On open, the first item is not auto-selected unless the list contains exactly one item. When
  nothing is selected, the detail pane shows a compact instruction: `Select a ROM to see its
  files and metadata.`
- The detail pane header is sticky within the pane and includes a close button only when the
  pane is an overlay sheet.
- Selecting a row updates the detail pane without animation; the selected row gets
  `--color-selection-bg`, a `2px` leading `--color-selection-rule`, and `aria-selected="true"`.

**Dialogs and sheets**

- **Modal dialog:** centred, widths `480 / 640 / 720 / 840px`, top-aligned at `12vh`, overlay
  backdrop, chamfered top-right corner `12px`, focus trapped, `Esc` closes unless a destructive
  operation is running. Default focus goes to the least destructive meaningful action.
- **Side sheet:** right edge, width `420px` (or `480px` for long plans), full content height,
  border-left, used for operation details on narrow windows. On standard windows, plan
  previews use a centered dialog.
- **Destructive confirmation:** modal, coral accent only on the destructive button and header
  icon; the destructive button is never focused by default. The dialog MUST state what
  changes, where, and whether the action is reversible.
- **Reinforced confirmation (Phase 2, irreversible):** a modal that requires typing an exact
  identifier (for example the device path `/dev/sdb`) into a mono input, with the confirm button
  disabled until it matches. Include a second explicit checkbox acknowledging data loss. Do
  not autofocus the confirm or the text field; focus starts on `Cancel`. No keyboard shortcut
  confirms it.

### 3.4 Tables and data density

- Header row height `32px`, sticky inside the table scroll area, `caption` weight 600, sentence
  case, background `--color-bg-surface` with a bottom border. Sortable columns show a small
  chevron; sorted columns expose `aria-sort`.
- Row height `32px` default, `28px` compact. Use a bottom hairline, not zebra striping. Hover
  uses `--color-bg-hover`.
- Numerical columns (size, file count, counts) are right-aligned and mono/tabular; text columns
  left-aligned; status icons sit in a dedicated 32 px column. Do not centre long text.
- Long names truncate at the end with ellipsis; the row tooltip and detail pane show the full
  name. Paths use middle truncation that preserves the basename and final folder; full path is
  in the tooltip/detail pane.
- Tables with more than 500 rows MUST be virtualized (only visible rows in the DOM) while
  preserving keyboard focus and accessible row counts. Render a skeleton with the table header
  visible while loading.
- Empty table state appears inside the table body with an icon, explanation, and the single
  relevant action; never show a blank white/dark rectangle.

---

## 4. Component library

Every component uses semantic tokens from §2 and spacing tokens from §3. States listed are
mandatory unless marked optional. Components are built with semantic HTML and ARIA; styling
hooks use `data-*` attributes for state rather than one-off classes.

### 4.1 Button

**Variants**

| Variant | Appearance | Use |
|---|---|---|
| Primary | Probe Amber fill, Accent Ink text, 1 px darker bottom edge | One main action per view/region: `Scan SD card`, `Open library`, `Move to Trash` (in confirm dialog) |
| Secondary | Surface fill, `--color-border-strong` border, primary text | Supporting actions: `Find SD`, `Export`, `Choose profile` |
| Ghost | Transparent, secondary text; hover `--color-bg-hover` | Toolbar and inline actions that are not primary |
| Destructive | Solid coral fill (`--color-danger-fill`) with `--color-danger-on-fill` text; hover and pressed tones from the semantic table | Only the final destructive action after review: `Delete permanently`, `Empty trash`, `Erase SD card` |
| Link | Accent text, underline on hover/focus | Navigating to documentation or related views; never used for destructive actions |

**Sizes:** small `28px` height (compact toolbars), default `32px`, large `40px` (dialog footer,
empty-state CTA). Horizontal padding: `12px` small/default, `16px` large. Icon is `16px`
inside small/default, `20px` inside large; gap `8px`.

**States:** default, hover, active/pressed (translate `0 1px` down and darken fill), focus
(`2px` focus ring, `2px` offset), disabled (neutral surface, subtle border, tertiary text,
`cursor: not-allowed`; no amber or coral fill), loading (spinner replaces optional leading
icon; label stays visible; width does not jump).

**Behaviour and rules**

- Labels are verbs in sentence case that describe the result: `Scan SD card`, `Cancel scan`,
  `Move to Trash`, `Restore`. Never use `OK` or `Submit`.
- Buttons do not use all caps or title case. Icons in buttons are optional; icon-only buttons
  are a separate component (4.2).
- While an operation is in progress, only the cancel/stop control remains active inside that
  region; all other buttons that would mutate the same card are disabled with a visible reason
  in the status area.
- Do not place two solid amber buttons in the same region. A destructive button never uses the
  primary amber fill.

### 4.2 Icon button

- `32 × 32 px` default, `40 × 40 px` large; icon `18px`/`20px`; background transparent, hover
  `--color-bg-hover`, active pressed, focus ring; tooltip below (or above when near the bottom
  edge).
- Always requires `aria-label` and a visible tooltip on hover and keyboard focus. Do not use
  icon-only buttons for destructive actions without a confirmation step.
- Examples: refresh devices, open command palette, copy hash, close sheet, expand row.

### 4.3 Inputs

**Text field, search, and mono field**

- Height `32px`, radius `4px`, background `--color-bg-inset` (read-only/technical fields may
  stay inset), border `1px` `--color-border-strong`, text `body` (or `data` for path/hash
  fields). Padding `8px 10px`.
- Label is always visible above the field in `small` 600, except inside a toolbar search where
  the icon plus placeholder are backed by an `aria-label` and a visible label in the expanded
  state. Placeholder is an example, never the label.
- States: default, hover (border lighter), focus (focus ring + border accent), filled, error
  (coral border, error text below with icon), disabled (reduced opacity but legible),
  read-only (inset background, no hover, copy icon available when useful).
- Search fields include a leading search icon and a clear button (`×`) that appears when the
  field has content; `Esc` clears focus if not inside a dialog; typing filters after 150 ms
  debounce. Search is case-insensitive and matches ROM title and file names.
- Error text explains how to fix the value; never only "Invalid input". Use `aria-invalid` and
  `aria-describedby` for errors and hints.

**Select / combobox**

- Trigger matches text field height with a chevron; listbox opens below with raised surface,
  `6px` radius, `max-height: 280px`, scrollable. Options are `32px` tall; selected option shows
  a check icon and primary text; hover uses `--color-bg-hover`.
- Supports typeahead, arrow keys, `Home`/`End`, `Enter`/`Space` to choose, `Esc` to close.
  The active option is announced by screen readers. A select with no placeholder always has a
  visible selected value.

**Checkbox, radio, switch**

- Checkbox `16 × 16 px`, radius `2px`, border `--color-border-strong`; checked fill Probe
  Amber with Accent Ink check; indeterminate state is a horizontal bar. Label hit area includes
  the label text (minimum 32 px tall row).
- Radio `16 × 16 px` circle, selected shows amber dot; used only for mutually exclusive
  options.
- Switch `36 × 20 px` track, `16px` thumb; used for settings that apply immediately (theme,
  compact density, motion preference). A switch never triggers a destructive action. Label
  sits to the left of the switch with helper text below.
- All three expose native semantics (`input` or `role="switch"`) and focus rings on the control
  itself.

**File picker and dropzone**

- Prefer the operating system's native file dialog for choosing ROMs, BIOS files, DATs,
  `chdman`, and OS images. The app never requires typing a path when a native picker is
  available.
- Dropzone: `1px` dashed `--color-border-strong`, radius `6px`, surface background, 24 px
  padding, centered icon + `Drop ROMs here` + secondary text with accepted formats. Dragover:
  border becomes amber and background gets `--color-selection-bg`. Error on drop: coral border
  and inline message naming the rejected files.
- Never accept a drop onto a destructive control or directly execute an operation; a drop
  opens the relevant preview/plan first.

### 4.4 Selection and navigation

**Test-pad rail item**

- `64px` wide × `60px` tall inside the `76px` rail; vertical layout: `34px` circular pad holding
  a `20px` icon, `micro` label beneath at 11 px. Inactive: transparent pad, `1px`
  `--color-border-strong` border, secondary icon, secondary label; hover: pad background
  `--color-bg-hover`, border accent, primary label; active: Probe Amber filled pad with Accent
  Ink icon, `4px` halo `rgba(255,178,63,0.18)`, primary label, and `aria-current="page"`.
- Items are links/buttons with keyboard focus; tooltip shows the full name and shortcut
  (`Devices (Ctrl+1)`). Labels: `Devices`, `Library`, `Queue`, `History`, `Settings`.
- Count badge on Queue for active/running operations; max `99+`; badge uses `--color-bg-raised`
  with border and mono text, not a solid coral dot unless an operation failed.

**Tabs**

- Underline tabs under page headers: `button` labels in `button` style, height `36px`, 2 px
  bottom rule; active tab has primary text and `2px` Probe Amber underline; inactive secondary
  text; hover text primary. Counts sit inside the tab label in mono text and parentheses:
  `ROMs (14,208)`. Use with roving tabindex and arrow key navigation.
- Tabs swap content in place without changing the page shell. Do not use tabs for sequential
  steps; use the stepper in 4.9.

**Segmented control**

- Height `32px`, surface fill, radius `4px`, 1 px border; options `28px` tall inside. Selected
  option uses `--color-bg-raised` with a 1 px border and amber text; unselected secondary text.
  Use for mutually exclusive view options (for example `Grid / List` or `All / Missing`). Never
  use segmented control as a primary action.

**Breadcrumbs and context**

- Breadcrumbs appear only when there are three or more levels (`Library / GBA / game`). Each
  segment is a link in secondary text; the current segment is primary and not a link. Separator
  is `/` in mono text. On narrow windows, collapse intermediate levels into an ellipsis menu.
- The current device context appears in the app header as a compact chip with volume label and
  read-only lock icon; clicking opens the Devices view.

### 4.5 Reference labels, badges, and meters

**Reference label**

- `micro` mono text in `--color-text-tertiary`; examples: `VOL 01`, `SYS GBA`, `OP 0042`.
  Use `--color-text-secondary` above a panel title. Labels are generated from stable data
  (volume index, system id, operation id), never used as decorative numbering of arbitrary
  sections.
- Monogram badges for OS profiles: `24 × 24 px` tile with `--color-bg-raised`, 1 px
  `--color-border-strong` border, `4px` radius, mono 10 px 600 letters `ARK`, `EMU`, `MUO`,
  `BAT`, `KNU`. Full name follows in body text. Do not use vendor logos.

**Status chip**

- Height `24px`, padding `0 8px`, radius `2px`, 1 px border, `caption` 500 text, optional
  `12px` icon. Tones:
  - Neutral: surface, `--color-border-subtle`, secondary text.
  - Info: info text, info tint background, blue border (unverifiable BIOS, informational
    state, last-scanned metadata).
  - Success: success text and tint background (mounted, present, verified, complete).
  - Warning: warning text and tint background (missing BIOS, incomplete ROM, high space use).
  - Danger: danger text and tint background (failed operation, invalid image, unusable card).
- Status chips always combine an icon or a leading symbol with text; never use a colour dot
  alone. Chip text is never truncated; if space is tight, wrap the chip to the next line.
- Read-only chip uses the neutral outlined tone with a lock icon and `Read-only`; it is never
  red and never a standalone coloured dot.
- Profile confidence: `High confidence` (success), `Medium confidence` (warning), `Low
  confidence` (danger), `Manual profile` (info, outlined). Do not show raw algorithm terms in
  the label.

**Confidence meter**

- Five `8 × 8 px` square pips with `2px` gaps plus a text label. The pips encode the
  core-computed confidence level, not the raw marker score: 5 filled pips in teal for `High
  confidence`, 3 filled pips in yellow for `Medium confidence`, and 1 filled pip in coral for
  `Low confidence`; unfilled pips use a `--color-border-strong` outline. `Manual profile` is an
  info-style chip without pips. The level label is computed in the core and MUST be present;
  a numeric score, if shown, is secondary mono text and never replaces the label. The UI MUST
  NOT derive a level from raw marker counts.

**Capacity meter (SD sector strip)**

- A horizontal strip of 24 equal rectangles, `8px` tall, `2px` gap, total width up to 280 px;
  used capacity filled with `--color-action-bg` (amber) when normal, warning colour when used
  ≥ 90%, track `--color-border-subtle`. Always pair with the text `42.1 GB used of 119.2 GB`
  and a free-space line `77.1 GB free`. The meter has `role="meter"` with `aria-valuemin`,
  `aria-valuemax`, `aria-valuenow`, and `aria-valuetext`. At compact widths, labels wrap below
  the strip; the strip never shrinks below 160 px.

**Progress bar and stepper**

- Determinate progress: `8px` track, radius `2px`, fill Probe Amber; label above shows the
  operation and percentage, and detail text shows `12 of 48 files · 4.2 GB / 16.8 GB` when
  known. Do not animate the numeric value; update from actual progress events.
- Indeterminate progress: same track with a moving 24 px highlight; always pair with a status
  label `Working…` and `aria-live="polite"` text updates. Under reduced motion, the highlight
  is static and striped.
- Scan/operation stepper: vertical list of steps, `24px` step icon column, `body` label, status
  text below in `caption`. States: pending (outlined circle), active (amber ring + text
  primary), done (teal check + primary text), warning (yellow alert + secondary), failed
  (coral × + error text). Steps are informational, never clickable to skip.

### 4.6 Cards and panels

**Base panel**

- Surface `--color-bg-surface`, 1 px `--color-border-subtle`, top-right chamfer `8px`
  (`--chamfer-sm`), padding `20px` (`24px` for primary panels). Title in `heading-2`, optional
  micro eyebrow above, optional trailing toolbar of icon buttons. Content spacing uses 12 px
  and 16 px tokens.
- A panel is not automatically a button. Clickable cards (devices, ROMs in grid view) use a
  semantic button/link and show hover border `--color-border-strong`, focus ring, and
  `cursor: pointer`. Non-clickable panels may contain buttons inside.
- Do not nest panels inside panels. Use dividers and section headings instead. A card inside a
  page panel is allowed only for repeated items (devices, systems, operations).

**Device card**

- Structure: eyebrow `VOL 01 / USB`; device model in `heading-1` (or volume label fallback);
  mono device path (`/dev/sdb`) and capacity; partition/list summary; capacity meter; status
  row with profile monogram/name, read-only chip, last scan state; actions at the bottom
  (`Scan SD card` primary, `Open library` if a scan exists, overflow menu for `Forget device`).
- States: disconnected (muted, card remains for a moment with `Disconnected` chip and
  `Remove` action), connected un-scanned, scanning (progress summary + cancel), scanned,
  error (inline danger callout with retry), manual profile pending.
- One large card per row on standard widths; two-column grid of cards on wide windows (`≥
  1440px`). Card minimum width `360px`. Clicking the card body selects the device; the primary
  action is explicit and never hidden only behind a double-click.

**System card / sidebar row**

- Row shows system name, ROM count, and optional warning icon/count; active row uses selection
  background and 2 px amber-leading rule. System monogram/tag is the stable lowercase system
  id in mono (`gba`, `psx`, `snes`) in secondary text, not a separate logo.

**Empty state**

- Centered block inside the relevant panel: line icon `40px` in `--color-text-tertiary`,
  `heading-2` title, one or two lines of guidance (max 52 characters per line), single primary
  action. Optional small schematic dot-grid background at 4% opacity. No mascots, no jokes, no
  large illustration in v1.
- Examples: `No SD cards found` / `Insert a card and click Find SD.` action `Find SD`; `No ROMs
  in this system` / `Add ROMs or check that the system folder exists on the SD card.` action
  `Add ROMs` (available when writes are enabled).

### 4.7 Data display components

**ROM table**

- Columns: selection checkbox (optional), Name, Format, Size (right-aligned), Files (right-
  aligned count), Status (warning/incomplete/duplicate indicators). System is shown in the
  page context when a system is filtered, and as a column in the All systems view.
- Multi-file entries show a `▸` disclosure button before the name in a `28px` hit target; the
  expanded row lists each file path in `data` type with its size. The disclosure has
  `aria-expanded`; keyboard `Right`/`Left` expands/collapses.
- Incomplete entries show a yellow warning icon + `Incomplete` text in the Status column and
  in the detail pane callout. Incomplete multi-file ROMs cannot be selected for write
  operations.
- Selection: checkbox per row, `Shift` range select, header checkbox for all visible rows;
  selected count appears in a sticky toolbar (`3 selected` + actions). Selection persists when
  scrolling if virtualized; clear selection when leaving the view or when the device changes,
  with a toast confirmation only for bulk actions.

**Detail pane**

- Header: title in `heading-1`, system badge, close button only for overlay; body sections:
  `Overview` (system, format, size, file count), `Files` (mono list with sizes and copy action),
  `Hashes` (CRC32, MD5, SHA-1 in mono, copy per field; hashes shown as `Not calculated` until
  available), `BIOS requirements` (present/missing/unverifiable), `Metadata` (when Phase 1
  metadata is available: game title, region, source, sync state), `History` (last operation
  affecting this ROM).
- Facts use a two-column definition list: label in `caption` secondary, value in `body` primary;
  long values wrap anywhere for paths and hashes. Sticky section navigation appears only if
  there are more than four sections.

**BIOS checklist**

- Grouped by system; each row: status icon, file name in mono, `Present` / `Missing` /
  `Unverifiable` status chip, required-by systems as small neutral chips, and a path/location
  line if present. Missing BIOS rows appear in a dedicated summary at the top of the BIOS tab:
  `2 required BIOS files are missing`. Missing rows include a `Copy file name` action and guidance
  (`Place scph5501.bin in bios/`). Never show a download button for BIOS files.

**Emulator list**

- Grouped by system, each row: system name, command template in mono wrapped across lines,
  config source path (`es_systems.cfg`) and an info icon with tooltip. Missing config shows an
  info/warning callout at the top: `es_systems.cfg was not found. Emulators could not be
  listed.` System with ROMs but no emulator shows a yellow `No emulator configured` chip.

**Warnings and errors**

- **Inline callout:** full width of its container, left border `3px` in semantic colour,
  translucent tint background, `16px` status icon in a `20px` aligned column, title `body-
  strong`, body `small`, optional action link. Tones: info, success, warning, danger. Use
  callouts for persistent page-level state (read-only, low confidence, missing config).
- **Field error:** coral text `caption` below the control with a `12px` alert icon, linked by
  `aria-describedby`.
- **Toast:** bottom-right, width `360px`, raised surface, chamfer `8px`, status icon, message,
  optional action (`Undo`, `View in Trash`), close icon button. Auto-dismiss after 6 s; pause on
  hover/focus; errors that need action use callouts/dialogs, not toasts alone. Toasts stack up
  to three, newest at the bottom; live region is `polite` (or `assertive` for failures).
- **Never** rely on a toast for information needed to recover from an error.

### 4.8 Overlays, plan sheets, and feedback

**Operation plan dialog**

- Title: imperative sentence describing the change (`Move 3 items to Trash`, `Rename 12 ROMs`).
- Subtitle: device name, volume, and profile context in caption/secondary text.
- **Summary strip:** up to four facts in a row — items affected, files affected, space required
  or freed, collisions. Values in mono/tabular.
- **Change list:** grouped by action (`Rename`, `Move`, `Replace`, `Skip`), each row with a
  status icon, current value → new value in mono, and a short reason (`DAT match`, `Name
  collision`). Collisions are always explicit and require a per-item choice (skip, rename,
  replace) before confirming; default is skip.
- **Space check:** before/after free space with capacity strip; if insufficient, show danger
  callout and disable confirm.
- **Footer:** `Cancel` secondary at left; primary action at right with exact verb, disabled
  until blocking issues are resolved. For destructive Phase 1 operations, the primary button
  uses the destructive coral style only when the action is irreversible; `Move to Trash` is
  reversible and uses the primary amber style in its confirmation dialog.
- Preview does not modify the card. Closing the dialog discards the preview; closing during an
  executing operation shows `Stop operation?` confirmation and never silently abandons.

**History and trash rows**

- History table columns: Time, Operation, Device, Result, Undo. Result chip: `Completed`
  (success), `Cancelled` (neutral), `Failed` (danger), `Partially completed` (warning). Undo
  action is a ghost button `Undo`; when unavailable, render disabled with an adjacent tooltip or
  inline note explaining why (`Files changed since this operation`). Row expansion shows the
  plan summary and affected paths in mono.
- Trash table columns: Name, Type/System, Size, Original path, Deleted. Actions: `Restore`
  (primary in row detail), `Delete permanently` (destructive, requires confirmation). Empty
  trash button sits in the toolbar, destructive variant, disabled when empty.

**Settings layout**

- Grouped sections stacked vertically, max width `820px`; each setting row has label, helper
  text, and control right-aligned; group headings in
  `heading-2`; sections separated by 32 px. No cards inside cards. Save behaviour is explicit:
  toggles apply immediately with a toast on success; text/path fields use `Save` button with
  inline validation. ScreenScraper credentials show only `Stored in system keyring` or
  `Session only`, never a password value.

---

## 5. Screen blueprints

### 5.1 Navigation map

The rail has exactly five primary destinations. All other views live inside them as tabs,
sheets, or dialogs.

| Rail item | Purpose | Primary content | Primary action |
|---|---|---|---|
| **Devices** | Find and select an SD card; show device details and scan entry points | Device cards, selected-card summary, recent activity | `Scan SD card` / `Find SD` |
| **Library** | Inspect the detected library on the selected card | Systems, ROM table, ROM detail, BIOS, Emulators | `Add ROMs` (when writes are available) |
| **Queue** | Show running and waiting operations with progress | Operation list, per-operation progress, cancel controls | `Cancel operation` |
| **History** | Review completed operations and recover deleted items | History table, Trash tab | `Undo` / `Restore` |
| **Settings** | Configure integrations, safe tools, and appearance | Settings sections, About | Context-specific save/apply |

- On launch, open **Devices** with no card selected if none was active; if a previous device
  is still connected, restore selection but do not auto-scan without explicit action.
- A device must be selected before Library shows data. If no device is selected, Library shows
  an empty state with `Go to Devices`.
- If a scan is running and the user navigates away, scanning continues in the Queue; the
  Devices card and status bar keep live progress.
- The app header always shows the active device context as a chip, even when the selected view
  is Queue or History, so operations are never ambiguous about their target.
- Buttons that write to the card are disabled while the selected profile is doubtful or
  unconfirmed, with the reason visible in the page header and a `Choose profile` action. The
  tooltip on a disabled button explains the same reason.

### 5.2 Devices (Bench)

**Purpose:** choose a card, understand what it is before touching it, and start a read-only
scan. In Phase 2, this screen also exposes device diagnostics, backup, flash, and reset entry
points in the selected-device action menu.

```text
┌ PAGE HEADER ──────────────────────────────────────────────────────────────────┐
│ DEVICES / READ-ONLY SCAN                                      [Find SD] [↻]    │
│ Devices                                                                       │
│ Select an SD card to inspect its operating system and library.               │
└───────────────────────────────────────────────────────────────────────────────┘

  Connected cards · 2
  ┌──────────────────────────────────────────────┐  ┌──────────────────────────────┐
  │ VOL 01 / USB                [Connected] [RO] │  │ VOL 02 / USB        [Connected]│
  │ R36S SD Card                                 │  │ Card reader                  │
  │ /dev/sdb · 119.2 GB · 2 partitions           │  │ /dev/sdc · 32.0 GB           │
  │ [■■■■■■■■■■■■□□□□□□□□□□□□□□]                  │  │ [■■■■■■■■■■■■■■■■□□□□□□□□□□□]  │
  │ 42.1 GB used of 119.2 GB                     │  │ ...                          │
  │ [ARK] ArkOS · Scanned 2 minutes ago           │  │ Not scanned yet              │
  │                                              │  │                              │
  │ [Scan SD card]  [Open library]  [⋯]          │  │ [Scan SD card]  [⋯]          │
  └──────────────────────────────────────────────┘  └──────────────────────────────┘

  Recent activity
  ┌──────────────────────────────────────────────────────────────────────────────┐
  │ 25 Dec 2026 · 21:42   Scan completed   VOL 01 · ArkOS · 14,208 ROMs   View  │
  └──────────────────────────────────────────────────────────────────────────────┘
```

**Content and behaviour**

- A card is a detected removable device. The card title prefers the volume label or model,
  falling back to `Removable device`. Device path and capacity are always shown in mono.
  Partition count and filesystem summary appear in the metadata line; the full partition list
  appears in the selected-card summary below the card list.
- `Read-only` chip indicates scans are mounted read-only. `Connected` chip uses success tone;
  no chip is shown for a card that has been removed while retained in UI (use `Disconnected`
  neutral/danger).
- If a card has no detectable partitions, the card still appears with an explanation
  `No readable partitions found` and disabled `Scan SD card`; `Find SD` remains available.
- `Find SD` calls the OS picker flow through the helper and refreshes the list. `Refresh` is an
  icon button with tooltip and spins for at least one frame only when the list is being
  fetched.
- Scanning a card navigates to the Scan view (§5.3); existing scan results open the Library on
  the last scanned volume.
- **Selected-card summary** below the cards shows the partition table (path, filesystem,
  label, size, mount state) and, if the device is disconnected, keeps the last known data
  labelled with a timestamp. This is also where Phase 2 actions live:
  `View device details`, `Back up`, `Flash SD card`, `Factory reset`.
- **Empty state:** `No SD cards found` / `Insert a card into the reader and click Find SD.` /
  action `Find SD`. Show an illustration of the Probe Card mark paired with a single amber
  probe line on a dot grid.
- **Errors:** helper unavailable shows a danger callout at the top with `Helper unavailable` /
  `R36Tools could not start its privileged helper. Check the installation and try again.`
  and a `Retry` action. Authorization cancelled shows a warning callout: `Authorization
  cancelled` / `No changes were made to the SD card.` No raw command output or stack trace in
  the UI; details go to an expandable `Diagnostics` secondary disclosure in mono text.

### 5.3 Scan view

**Purpose:** show read-only progress, allow cancellation, and make it clear that nothing is
being written to the card.

```text
┌ PAGE HEADER ──────────────────────────────────────────────────────────────────┐
│ DEVICE / VOL 01                                                               │
│ Scanning R36S SD Card                        [Read-only scan]   [Cancel scan] │
│ /dev/sdb · ArkOS detection in progress · 42.1 GB used of 119.2 GB             │
└───────────────────────────────────────────────────────────────────────────────┘

  ┌ Read-only scan ────────────────────────────────────────────────────────────┐
  │  [lock] R36Tools will not write to this SD card while scanning.                │
  └────────────────────────────────────────────────────────────────────────────┘

  Identify OS
  [ok] Read volume labels and markers                          Done
  [ok] Inspect system structure                                Done

  Build inventory
  [..] Index GBA                                              842 of 1,204 ROMs
  [  ] Index PlayStation                                      312 ROMs
  [  ] Index Super Nintendo                                   2,331 ROMs
  [  ] Check BIOS files                                       2 of 3 systems
  [  ] Read emulator configuration                            Pending

  [██████████████░░░░░░░░░░░░░░░░░░░░░░]  46%   ·   3,180 items indexed
```

**Content and behaviour**

- Stepper items reflect real scan stages and counts from the core. Labels are plain nouns and
  verbs: `Read volume labels and markers`, `Inspect system structure`, `Index GBA`,
  `Check BIOS files`, `Read emulator configuration`. Do not show stages the core does not
  actually report; if work is opaque, show a single indeterminate progress row with honest
  text.
- `Cancel scan` is always visible while scanning; it requests cooperative cancellation and
  shows `Stopping after the current file…` until the core confirms. The card remains mounted
  read-only until cleanup completes.
- On completion, the view transitions to the Library with `Scan complete` toast (or inline
  success header) summarising `14,208 ROMs · 12 systems · 3 BIOS missing`.
- On cancellation, show a neutral/warning result screen: `Scan cancelled` / `No changes were
  made to the SD card.` with actions `Scan again` and `Back to Devices`. If partial inventory is
  available, offer `Open partial library` only when the core marks it consistent; otherwise do
  not expose incomplete data.
- On error, show an inline danger callout with a concrete retry path; never leave the progress
  bar frozen. If the card was removed, text says `The SD card was disconnected before the scan
  finished.` and `Back to Devices` becomes primary.

### 5.4 Library

**Purpose:** inspect ROMs, BIOS, and emulators for the selected card, without writing unless
the user explicitly chooses a write operation. The Library has three tabs: `ROMs`, `BIOS`,
`Emulators`.

#### Shared Library header

```text
┌ PAGE HEADER ──────────────────────────────────────────────────────────────────┐
│ DEVICE / VOL 01                                                               │
│ Library · ArkOS                                   [Scan again]  [Add ROMs ▾]  │
│ /dev/sdb1 · 119.2 GB · [ARK] ArkOS · High confidence · [Read-only]            │
│                                                                               │
│  ROMs (14,208)      BIOS (3)      Emulators (12)                              │
└───────────────────────────────────────────────────────────────────────────────┘
```

- The header has a sticky context bar at the top of the Library scroll container. When the
  profile is doubtful or unconfirmed, the
  metadata line gains a warning chip and a callout appears above the tabs:
  `This card does not match a single OS profile. Read-only mode is active until you confirm a
  profile.` with action `Choose profile`. Write actions (`Add ROMs`) stay disabled until the
  user confirms a profile or selects one manually.
- If no scan has been run on the selected card, the content area shows an empty state with
  `Scan this card before opening the library.` actions `Scan SD card` and `Back to Devices`.
- `ROMs` tab is the default. `BIOS` and `Emulators` tabs use count of known/required items and
  configured emulators; tab labels stay visible at narrow widths, wrapping the tab bar if
  needed.
- The `Read-only` chip reflects the browsing state: no write plan is active on the card.
  Confirmed operations are handled by the helper under their plan and show their own state;
  R36Tools never leaves a card mounted read-write for browsing.

#### ROMs tab

```text
┌───────────────┬───────────────────────────────────────────────┬───────────────┐
│ Systems       │ [Search ROMs…] [Format: All ▾] [Status ▾]      │ Detail        │
│               ├───────────────────────────────────────────────┼───────────────┤
│ All    14,208 │ [ ]  Name            Format  Size   Files Status │ game          │
│ GBA     1,204 │ [ ]  Advance Wars    .zip    16 MB  1     —      │               │
│ PSX       312 │ [>]  Metal Gear Sol. .cue    1.2 GB 3     [!]    │ Systems       │
│ SNES    2,331 │      ...                                        │ ...           │
│ ...           │                                                 │               │
│               │                                                 │               │
│ [Manage       │                                                 │               │
│  systems ▾]   │  [──── 3 selected · Rename by DAT · Move to ...]│               │
└───────────────┴───────────────────────────────────────────────┴───────────────┘
```

The content area has three columns: **left systems sidebar** `208px`, **centre ROM table**
flexible, and **right detail pane** `360px` (`400px` on wide). The horizontal toolbar above the
table contains search, format filter, and status filter. A sticky selection toolbar replaces
the filter toolbar only when rows are selected; it contains the selected count and contextual
actions (`Move to Trash`, `Rename by DAT`, `Group into .m3u`, `Convert to CHD` as available in
later plans). On compact widths the detail pane becomes an overlay sheet and the sidebar
collapses into a `System: All ▾` select in the toolbar.

- Systems sidebar rows: system name, ROM count, warning count. `All` at top. Active row uses
  selection styling. On compact widths the sidebar collapses into a `System: All ▾` select in
  the toolbar.
- ROM detail default (nothing selected): `Select a ROM to see its files, hashes, and metadata.`
  with a small `rom` icon. Selecting a row shows detail. ROM selection is single-select for
  details; multi-select checkboxes drive bulk actions.
- Incomplete rows show warning status and cannot enter write actions; the detail pane shows a
  yellow callout: `Incomplete multi-file ROM` / `3 of 4 referenced files were found. Restore
  the missing file before changing this ROM.` plus the missing path in mono.
- ROM with missing BIOS requirement shows a warning chip in detail and a link to the BIOS tab
  filtered to that system.
- Keyboard: `/` focuses search; `Up`/`Down` moves selection; `Enter` opens detail focus;
  `Space` toggles checkbox; `Esc` clears search if focused, otherwise clears selection.
- Empty states: no ROMs in profile (primary `Scan again` or `Add ROMs`); no ROMs match filters
  (`No ROMs match these filters.` action `Clear filters`).

#### BIOS tab

```text
┌ PAGE HEADER (context continues)                                              ┐
│  ROMs (14,208)      BIOS (3)      Emulators (12)                              │
└───────────────────────────────────────────────────────────────────────────────┘

  [!] 2 required BIOS files are missing
      Place the files in bios/ on the SD card. R36Tools never downloads BIOS files.

  ┌─ GBA ──────────────────────────────────────────────────────────────────────┐
  │ [ok] gba_bios.bin        Present      Required by GBA               bios/    │
  └────────────────────────────────────────────────────────────────────────────┘
  ┌─ PlayStation ──────────────────────────────────────────────────────────────┐
  │ [x] scph5501.bin        Missing      Required by PlayStation       —         │
  │ [x] scph5500.bin        Missing      Required by PlayStation       —         │
  │ [  ] scph5502.bin        Unverifiable Required by PlayStation       [Copy]   │
  └────────────────────────────────────────────────────────────────────────────┘
```

- Summary callout appears only when required BIOS is missing or unverifiable; when all are
  present, use a quiet success line `All required BIOS files are present for the detected
  systems.` rather than a celebratory banner.
- Rows grouped by system; within a group, missing files first, then unverifiable, then present.
- Status chips: `Present` (teal, check), `Missing` (yellow, alert), `Unverifiable` (info, info
  icon). Each row shows required-by system chips and the found path if present.
- `Unverifiable` appears when the file exists but the profile marks verification unavailable;
  explain in a tooltip: `File found, but R36Tools cannot verify its contents for this
  profile.` Never present unverifiable as present.
- Empty state: `No BIOS files required` / `This profile does not list required BIOS files for
  its systems.`

#### Emulators tab

```text
┌ PAGE HEADER (context continues)                                              ┐
│  ROMs (14,208)      BIOS (3)      Emulators (12)                              │
└───────────────────────────────────────────────────────────────────────────────┘

  ┌─ GBA ──────────────────────────────────────────────────────────────────────┐
  │ Command   /usr/bin/retroarch -L /cores/mgba_libretro.so %ROM%   [Copy]       │
  │ Source    home/ark/.emulationstation/es_systems.cfg                          │
  └────────────────────────────────────────────────────────────────────────────┘
  ┌─ PlayStation ──────────────────────────────────────────────────────────────┐
  │ [!] No emulator configured                                                   │
  │ Source    home/ark/.emulationstation/es_systems.cfg                          │
  └────────────────────────────────────────────────────────────────────────────┘
```

- Group by system; show command template in mono with wrap and a copy icon button; show source
  config path in mono secondary text.
- Systems with detected ROMs but no configured emulator show a warning chip and the inline
  message; systems without ROMs and without emulator are not listed by default and can be
  revealed with a secondary toggle `Show unconfigured systems`.
- Missing `es_systems.cfg` shows a persistent warning callout at the top with the profile's
  expected path and the message `es_systems.cfg was not found. Emulator configuration could not
  be read.` The tab remains useful as an empty state, not an error page.

### 5.5 Operation plan dialog

```text
                    ┌──────────────────────────────────────────────┐
                    │ Move 3 items to Trash?                [×]    │
                    │ VOL 01 · ArkOS · /dev/sdb1                    │
                    ├──────────────────────────────────────────────┤
                    │  3 items    4 files    1.2 GB freed   0 conflicts
                    │                                              │
                    │  Moves to .r36tools/trash                    │
                    │  ┌────────────────────────────────────────┐  │
                    │  │ ▸ game.cue + 2 files       1.1 GB      │  │
                    │  │ ▸ disc.chd                 102 MB      │  │
                    │  │ ▸ manual.pdf               2 MB        │  │
                    │  └────────────────────────────────────────┘  │
                    │                                              │
                    │  [ i ] You can restore these items from      │
                    │        History → Trash.                      │
                    │                                              │
                    │                            [Cancel] [Move to │
                    │                                      Trash]  │
                    └──────────────────────────────────────────────┘
```

- Width `720px`, top-right chamfer `12px`, title `heading-1`, context line caption.
- Summary strip is four facts max; values in mono/tabular and labels in `caption` sentence
  case (`items`, `files`, `freed`, `conflicts`) in secondary text. Do not set prose in
  uppercase `micro` style.
- Long change lists scroll inside a max-height `320px` region with sticky summary/footer.
- For collision rows, use a compact inline select (`Skip` default, `Rename`, `Replace`) and
  show `current → new` in mono. `Replace` option reveals a small coral `Overwrites existing
  file` warning tag.
- Footer buttons align right; `Cancel` ghost/secondary, primary action exact verb. Focus starts
  on `Cancel` for destructive actions; for non-destructive plans focus starts on the primary.
- While executing, replace action buttons with progress (`42% · 2 of 3 items`) and a single
  `Stop operation` button; the dialog cannot be dismissed by clicking the backdrop while
  executing.

### 5.6 Queue

**Purpose:** make ongoing and waiting work legible, cancellable, and serialized per device.

```text
┌ PAGE HEADER ──────────────────────────────────────────────────────────────────┐
│ OPERATIONS / 2 ACTIVE                                                          │
│ Queue                                                                          │
│ Operations run one at a time per SD card.                                     │
└───────────────────────────────────────────────────────────────────────────────┘

  Running
  ┌──────────────────────────────────────────────────────────────────────────────┐
  │ VOL 01 · Convert to CHD                                      [Stop operation]│
  │ disc1.cue → disc1.chd                                                        │
  │ [██████████████████░░░░░░░░░░░░░░░░]  56% · 1.2 GB / 2.1 GB · 00:42 left     │
  └──────────────────────────────────────────────────────────────────────────────┘

  Waiting
  ┌──────────────────────────────────────────────────────────────────────────────┐
  │ VOL 01 · Move 3 items to Trash                                [Remove]       │
  │ Waiting for the current operation on this card.                              │
  └──────────────────────────────────────────────────────────────────────────────┘
```

- Running card shows operation type, target device volume, item name(s), determinate or
  indeterminate progress, bytes/items processed, elapsed time, and `Stop operation`.
- `Stop operation` is a secondary button at rest. On hover and focus its border and label
  switch to `--color-danger`. Activating it opens a compact confirmation, `Stop this
  operation?`, that names the cleanup or partial-result consequence and offers `Keep running`
  (default focus) and `Stop operation` (destructive style). For read-only scans and backups,
  where stopping is safe, the button may request cooperative cancellation directly.
- Waiting card shows why it is waiting (`Waiting for the current operation on this card.` or
  `Waiting for administrator authorization.`) and `Remove` to dequeue only if not started.
- Completed/failed operations move to History; Queue shows an empty state when idle: `No
  operations running` / `Operations you start will appear here.` with action `Go to Devices`.
- Queue updates via Tauri events; progress bars do not reorder cards while running. Preserve
  keyboard focus on the Stop button if it was activated; after stop completes, focus moves to
  the result message.

### 5.7 History and trash

**Purpose:** audit what changed and recover from mistakes. The History screen has two tabs:
`History` (default) and `Trash (n)`.

#### History tab

```text
┌ PAGE HEADER ──────────────────────────────────────────────────────────────────┐
│ DEVICES / HISTORY                                                              │
│ History and trash                                                              │
│ Every change made by R36Tools is recorded here.                               │
│  History (12)      Trash (3)                                                  │
└───────────────────────────────────────────────────────────────────────────────┘

  [Search history…]   [Device: All ▾]   [Result: All ▾]

  Time                  Operation              Device     Result       Undo
  ─────────────────────────────────────────────────────────────────────────────
  25 Dec 2026 · 21:42   Scan library           VOL 01     [ok] Completed —
  25 Dec 2026 · 21:35   Move 3 items to Trash  VOL 01     [ok] Completed [Undo]
  24 Dec 2026 · 18:10   Convert to CHD         VOL 02     [—]  Cancelled [Undo]
  24 Dec 2026 · 17:52   Rename by DAT          VOL 01     [x]  Failed    —
```

- Columns: Time (mono caption), Operation (body), Device (mono volume + label), Result chip,
  Undo (ghost button or dash). Row expansion shows plan summary, affected paths, and result
  message; failures show an inline danger callout with recovery guidance.
- Undo availability: button enabled only when the core marks the operation reversible and the
  files/device still match. When disabled, show a tooltip/inline message with the concrete
  reason: `Undo unavailable: files changed after this operation.` Never leave a disabled button
  unexplained in context.
- Filters: search matches operation names and paths (local UI hint: search is client-side over
  loaded history); device and result selects. Empty history: `No operations yet` / `Changes
  you make will be listed here.` Filtered empty: `No history matches these filters.` action
  `Clear filters`.
- Date format in table: `25 Dec 2026 · 21:42` local time; detail shows ISO 8601 timestamp in
  mono.

#### Trash tab

```text
  Trash · 3 items · 1.2 GB                                      [Empty trash]
  ┌──────────────────────────────────────────────────────────────────────────────┐
  │ [ ]  Name                  Type / System   Size    Original path      Deleted   │
  │ [ ]  game.cue + 2 files    PSX            1.1 GB  roms/psx/game.cue  25 Dec    │
  │ [ ]  disc.chd              PSX            102 MB  roms/psx/disc.chd  25 Dec    │
  │ [ ]  manual.pdf            Other          2 MB    roms/psx/manual.pdf 25 Dec    │
  └──────────────────────────────────────────────────────────────────────────────┘
```

- Each row expands to show all files in the trash item, original paths, operation id, and
  actions `Restore` and `Delete permanently`.
- **Deleting a ROM also moves its associated multimedia files** (such as the images
  referenced by its `gamelist.xml` entry) to Trash as part of the same item. The expanded
  row lists those files too; `Restore` brings the ROM and its multimedia files back
  together, and `Delete permanently` / `Empty trash` permanently deletes both.
- `Restore` checks for path conflicts; on conflict opens a dialog showing the occupied path
  with `Cancel` and `Restore with new name` (where supported by core; otherwise only `Cancel`
  and explanation). Do not overwrite.
- `Empty trash` is destructive coral, opens confirmation with exact item count and freed size;
  requires plan summary and explicit `Delete permanently` button. If trash is empty, the
  button is disabled and the table shows `Trash is empty` / `Items moved to Trash will appear
  here.` Emptying trash is the only action in Phase 1 that permanently deletes user files; it
  uses reinforced confirmation if the core marks it irreversible for the device (see §4.8).
- Restore/move results update the table and show a toast with `View in Library` when relevant.

### 5.8 Settings

**Sections (top to bottom):**

1. **Appearance** — Theme (`Dark` default, `Light`, `Follow system`) as radio group or segmented
   control; Density (`Comfortable`, `Compact`); Motion (`Follow system`, `Reduce motion`).
   Changes apply immediately.
2. **ScreenScraper** — Credentials status row (`Stored in system keyring` or `Session only`).
   `Edit credentials` opens a dialog with username/password fields; password is masked, never
   prefilled from storage, and there is no "show password" toggle. Helper text: `Credentials
   are stored in the system keyring when available.` Connection test button with clear result
   (success/error); rate-limit/account error copy from §7. No credentials in logs.
3. **Metadata tools** — DAT files list (name, path, added date; `Add DAT`, remove) and `chdman`
   path (text field with `Browse` and validation status `Found · version` or `Not found`).
   Validation runs on blur/Browse; invalid path shows field error.
4. **Cache** — cache size in mono, `Clear cache` destructive-ish action with confirmation
   showing freed space; never touches the SD card.
5. **About** — product lockup, version, license notices, link to documentation; no marketing
   content.

```text
┌ PAGE HEADER ──────────────────────────────────────────────────────────────────┐
│ SETTINGS                                                                       │
│ Settings                                                                       │
│ Preferences are stored on this computer, not on the SD card.                   │
└───────────────────────────────────────────────────────────────────────────────┘

  Appearance
  Theme             Dark ──────────────────────────────── [Dark] [Light] [System]
  Density           Comfortable ─────────────────────────── [Comfortable] [Compact]
  Motion            Follow system ───────────────────────── [Follow system] [Reduce]

  ScreenScraper
  Credentials       Stored in system keyring                         [Edit credentials]
  Connection        Not tested                                          [Test connection]

  Metadata tools
  DAT files         No-Intro GBA (2026-12-01)                         [Add DAT] [⋯]
  chdman            /usr/bin/chdman · Found · 0.7.1                   [Browse]
```

- Settings max width `820px`; group heading `heading-2` with `micro` eyebrow optional; rows
  use a two-column grid `200px` label / flexible control, helper text directly below the
  control. On narrow widths stack label above control.
- Destructive settings actions (`Remove DAT`, `Clear cache`) use ghost/destructive text
  buttons with confirmation only where files/cache are removed; removing a DAT does not delete
  ROMs.
- No language selector in v1; UI language is English per FR-17. If localization is added
  later, a Language setting follows the same row pattern.

### 5.9 Phase 2 blueprints

These screens extend the same shell, components, and safety patterns. They are documented now
so Phase 2 implementation does not invent a second visual language.

#### Device details / diagnostics

- Reached from a device card's overflow or selected-card summary. Page or side sheet title:
  `<Volume label or model>`, context `/dev/sdb · 119.2 GB`.
- Sections: identity (model, path, transport, capacity, removable flag, identity fingerprint
  shortened with copy), partition table (path, filesystem, label, size, mountpoint, read-only
  state), filesystem usage, installed OS summary (profile, version if known, confidence).
- Identity fingerprint is shown in mono truncated with copy button; tooltip explains it is used
  to verify the device before writes.
- No destructive actions on this screen; `Back up`, `Flash SD card`, and `Factory reset` are
  explicit secondary actions with clear labels.

#### Backup and restore

- Two modes selected with segmented control or cards: `Full image backup` (entire SD card,
  compressed image + checksum) and `Lightweight backup` (ROMs, saves, BIOS, configuration).
  Each mode card explains scope and approximate size before starting.
- Destination picker uses native folder chooser; shows free space at destination and validation.
- Backup page: operation stepper (Prepare, Read card, Compress, Verify checksum), progress with
  bytes and throughput in mono, `Cancel backup` always available. On cancellation, incomplete
  temporary file is removed and the UI says so.
- Restore page: select backup file (`.img`, archive, or lightweight manifest), validate
  checksum first, show target device identity and capacity check, then reuse the operation plan
  dialog with reinforced confirmation when overwriting a device.
- Result screen: `Backup complete` or `Restore complete`, checksum verification chip
  (`Verified` teal), destination path, duration, size; action `Open folder` / `View details`.

#### Flash SD card wizard

The wizard is a true sequence, so numbered steps with a horizontal stepper are appropriate.

```text
┌ PAGE HEADER ──────────────────────────────────────────────────────────────────┐
│ PHASE 2 / FLASH SD CARD                                                        │
│ Flash an SD card                                                               │
│ 01 Image  ───  02 Validate  ───  03 Target  ───  04 Confirm  ───  05 Flash     │
└───────────────────────────────────────────────────────────────────────────────┘
```

1. **Image:** native picker for local `.img`, `.img.gz`, `.img.xz`; show file name, size,
   format, and modified date in mono; reject unsupported files inline with explanation.
2. **Validate:** show integrity/checksum result if a checksum is available; `Verify checksum`
   action, `Validated` success chip, or danger callout with `Choose another image`. Block
   Next until validation completes or the image is confirmed readable without checksum when
   allowed.
3. **Target:** list removable devices with identity (model, path, capacity, partitions);
   host system disks are absent or explicitly disabled with reason `Contains the host system —
   cannot be written.` Select one target; show a prominent summary: `Writes will erase /dev/sdb`
   (R36S SD Card, 119.2 GB). If capacity is smaller than the image, show danger callout and
   disable Next.
4. **Confirm:** operation plan with image summary, target identity, capacity comparison (image
   vs device), and warnings. Reinforced confirmation: checkbox `I understand this erases all
   data on the selected SD card` plus typing the exact device path `/dev/sdb`. Confirm button
   `Erase and flash` is destructive coral, disabled until both match. No default focus on
   confirm; focus starts on `Cancel`.
5. **Flash:** progress with actual bytes/percent, throughput, elapsed/remaining estimate
   (mono), and `Cancel flash` always available. Show `Do not remove the SD card` warning with
   copy. After writing, run `Verify write` stage and show checksum verification. On completion:
   `SD card flashed` / `Verification passed` with actions `Eject` / `Done`; on failure show
   danger callout with recovery text and never report success. If device identity changes
   mid-operation, abort and show `Device identity changed` callout with no retry shortcut that
   skips selection.

#### Factory reset

- Entry screen with two explicit choices, never a single ambiguous `Reset` button:
  1. `Erase SD card` — remove all partitions and leave the card empty for a clean install.
  2. `Flash local image` — proceed to the Flash wizard with the chosen image.
- Both paths require the reinforced confirmation pattern from §3.3, show exact device
  identity/capacity, and explicitly state data loss. Host system disks are always rejected with
  a clear danger callout. Do not use the word "Clean" as a euphemism for erase.

---

## 6. Interaction patterns and flows

### 6.1 Core interaction rules

**State before action**

1. Select the SD card. Show its identity (label/model, path, capacity, partitions).
2. Show access mode and profile state in the page header before write controls.
3. Any write operation opens a plan preview. Only the explicit confirmation executes it.
4. During execution, keep progress and cancellation visible and prevent duplicate actions on
   the same card.
5. After completion, show what changed with a path to History, Trash, or Library.

**Plan → confirm → execute → result**

- **Plan:** compute changes, collisions, free space, and affected files without writing. Show
  the operation plan dialog (§5.5).
- **Confirm:** the primary button names the exact outcome (`Move to Trash`, `Rename 12 ROMs`,
  `Convert to CHD`). Focus starts on `Cancel` for destructive actions and on the primary for
  non-destructive actions. A destructive action never has a global keyboard shortcut.
- **Execute:** close the plan dialog into a running state or Queue view; keep the operation
  identity visible. Disable all other write actions on that card.
- **Result:** success shows a toast plus updated content; failure shows an inline danger
  callout or dialog with recovery guidance, and History records the failure. Never show a
  success toast for a partial or cancelled operation.

**Cancellation**

- Every long operation shows a clear `Cancel`/`Stop` control while running. The label follows
  the stage: `Cancel scan`, `Stop operation`, `Cancel backup`, `Cancel flash`.
- Cancelling requests a cooperative stop and shows `Stopping…` until confirmed. If cleanup
  fails, the UI stays in a warning state with `Cleanup incomplete` and names temporary files
  that were left behind; it does not claim the card is clean.
- Cancellation is allowed even when the operation is waiting for authorization; cancelling
  closes the pending request without writing.

**Profile uncertainty**

- The UI shows `High confidence`, `Medium confidence`, `Low confidence`, or `Manual profile`.
- If confidence is low or the profile is ambiguous, enter **read-only pending confirmation**:
  show a warning callout with the candidate profile(s), and actions `Use this profile` and
  `Choose another profile`. Write actions stay disabled until confirmed, even if the detected
  profile is the only candidate.
- If multiple profiles match, list candidates with their confidence labels and let the user
  choose one or rescan. Mark the resulting profile as `Manual profile` in the header.
- Manual selection is remembered per device identity for the session, never silently assumed
  for another card.

**Privilege elevation**

- Before invoking the OS authorization dialog, show the reason in the interface: for example,
  `R36Tools needs administrator permission to mount this SD card in read-only mode.`
- The OS polkit dialog is owned by the operating system. The app MUST NOT draw a password field
  or mimic a system prompt.
- While waiting, show `Waiting for authorization…` in the status bar and disabled action
  state. If authorization is denied or cancelled, show a neutral warning callout:
  `Authorization was cancelled. No changes were made to the SD card.`
- After a successful mount, show the volume state and access mode immediately. Never assume
  success from the helper call alone; reflect the mounted state from the session.

**Drag and drop and file pickers**

- Dropping files on the Library opens the Add ROMs plan preview (never writes directly).
  Dropping onto Devices is ignored.
- In any dropzone, show a full-target highlight (`--color-selection-bg`, amber border) and
  name the files being considered in the plan summary. If writes are unavailable (read-only
  profile or pending profile confirmation), the drop is rejected with a visible callout naming
  the reason; it never queues files silently.
- The native picker is the default for choosing files/folders. Drag-and-drop is an accelerator,
  not the only path.

**Data selection**

- Single click selects and updates detail; checkbox toggles multi-select; `Shift+click` selects
  a range; `Ctrl+click` toggles individual rows. A selected row visible in both states can't be
  ambiguous: checkbox checked and amber leading rule.
- Selection is scoped to the current view and current device. Changing device, tab, or system
  clears selection without confirmation unless a plan is open.
- Bulk action toolbar appears above the table and states `3 selected · 1 incomplete, excluded`.
  Incomplete ROMs are excluded from write actions and the reason is visible.

**Errors and recovery**

- Keep user input on failure; never clear a form or plan because an operation failed.
- Inline errors name the affected item and next step. Operation failures include a
  `View details` disclosure with structured details, not raw logs by default.
- Retry is offered only when idempotent or safe. Never offer `Retry` for a flash/overwrite
  operation that may have partially written; send the user back through validation and plan.
- If the SD card is removed mid-operation, stop, state that the card was disconnected, keep
  History accurate, and remove stale mount indicators.

### 6.2 Phase 1 flows

**First scan**

1. Devices opens with `Find SD` focused only when no devices are listed.
2. User selects `Scan SD card` on a card.
3. App shows privileged-mount explanation, waits for authorization, mounts read-only, navigates
   to Scan view.
4. Scan completes → Library opens with `ROMs` tab on `All` systems.
5. If detection is low-confidence, stop in read-only confirmation state before any action.

**Add ROMs (FR-07, FR-08)**

1. User chooses `Add ROMs` from Library toolbar or drops files. Native picker supports files
   and folders; folder import preserves relative structure under the target system folder.
2. Classification preview groups selected files by detected system using extension + profile.
   Unclassified files appear in an `Unclassified` group with a system selector; they are
   skipped by default.
3. Plan preview lists destination paths, duplicates by hash/name, collisions, and required
   space. Duplicate rows default to `Skip`; collisions require explicit `Skip`, `Rename`, or
   `Replace`; nothing overwrites by default.
4. Confirm primary action is `Add 12 ROMs`. Progress appears in Queue; Result toast
   `Added 12 ROMs` with `View in Library`. If some skipped/failed, result states the exact
   counts and opens a details view.

**Move to Trash and restore (FR-09, FR-10)**

1. Select one or more complete ROM items, files, or folders in Library; choose `Move to Trash`.
2. Plan dialog shows all files that compose each item and the trash destination. Incomplete
   multi-file items are blocked, not partially moved.
3. Confirm `Move to Trash` (amber primary because recoverable). Content updates; toast
   `Moved 3 items to Trash` with `View in Trash` and `Undo` when immediately reversible.
4. Restore from History → Trash: `Restore` checks for occupied paths. Conflict opens a dialog
   explaining the occupied path with `Cancel` and, when supported, `Restore with new name`;
   never overwrite silently. Success toast `Restored game.cue` with `Open in Library`.

**Rename by DAT (FR-11)**

1. From Library toolbar or selection toolbar choose `Rename by DAT`. If no DAT is registered,
   the action opens Settings → Metadata tools with an explanation instead of a dead end.
2. Preview shows matched count, unmatched items, and changes `current → new` in mono. Exact
   hash matches are labelled `Hash match`; name fallback `Name match` with yellow warning tone.
3. Collisions are blocking until resolved; unresolved collisions disable confirm.
4. Execute atomic renames, record operation in History, toast `Renamed 12 ROMs` with `Undo`.
   If files changed since preview, abort and show `Files changed before rename` with a rescan
   action.

**Multi-disc grouping (FR-12)**

1. Select a multi-disc set or use system action `Create .m3u`.
2. Plan preview shows the `.m3u` path and the ordered relative disc paths; existing `.m3u`
   shows as `Update` with a line diff. Disc images are never modified.
3. Result toast `Created set.m3u`; History entry is reversible by removing/restoring the file
   according to core capability.

**CHD conversion (FR-13)**

1. Action disabled with visible explanation when `chdman` is not configured; link to Settings.
2. Plan shows source files, temporary `.chd`, final destination, space required, and option
   `Keep originals` (default) or `Move originals to Trash after verification` (requires
   confirmation of that secondary move).
3. Convert to temporary file, verify, then replace atomically. Progress shows bytes and
   throughput; cancellation removes temporary files only. Failure leaves originals intact and
   shows a danger callout with the reason; no success partial state.

**ScreenScraper metadata (FR-14)**

1. Settings stores credentials in keyring or session. Metadata action (per ROM or bulk) opens
   preview after queries.
2. Review dialog shows candidate matches with thumbnail placeholders/actual media if cached,
   confidence, source id; doubtful matches are unchecked by default. `Apply` writes
   `gamelist.xml` preserving existing user fields and downloads media to profile paths.
3. Rate limiting and retries show progress text (`Waiting for ScreenScraper… retry 2 of 3`)
   without blocking local views. Offline mode shows a neutral warning and leaves cache usable.

**History and undo (FR-15)**

1. History lists operations with result and undo availability. Undo opens a plan-style preview
   of reverse changes, then executes.
2. Undo is offered only when device identity and affected files still match. If not, the action
   is disabled with an inline reason and no modal. Undo operations are themselves recorded.

### 6.3 Phase 2 flows

- **Full backup:** device details or Devices action → choose `Back up` → choose Full image →
  pick destination → plan/preview (estimated size, free space) → execute with progress and
  cancel → verify checksum → result.
- **Restore/flash:** select local image → validate → choose target device (host disks never
  selectable) → reinforced confirmation → write + verify → result. Device identity is
  rechecked before writing and during operation; identity change aborts with explicit copy.
- **Lightweight backup:** choose content groups (ROMs, saves, BIOS, configuration), destination
  folder, preview sizes, execute, verify manifest/checksum. Restore previews conflicts and
  never overwrites without explicit choice.
- **Factory reset:** choose `Erase SD card` or `Flash local image`, then reinforced
  confirmation; erase progress is irreversible, so no undo action is shown, only History
  record and clear completion state.

### 6.4 Keyboard model

| Shortcut | Action | Scope |
|---|---|---|
| `Ctrl+K` | Open command palette (`Go to…`, `Scan SD card`, `Find SD`, `Settings`) | Global |
| `Ctrl+1` | Go to Devices | Global |
| `Ctrl+2` | Go to Library | Global |
| `Ctrl+3` | Go to Queue | Global |
| `Ctrl+4` | Go to History and trash | Global |
| `Ctrl+5` | Go to Settings | Global |
| `/` | Focus Library search | Library when not typing |
| `Ctrl+F` | Focus current search/filter field | Library, History |
| `↑` / `↓` | Move row/list selection | Tables, lists, menus |
| `Space` | Toggle row checkbox | Tables |
| `Enter` | Open/activate focused item; confirm dialog primary only when non-destructive | Global |
| `Esc` | Close top overlay; clear search when focused; otherwise clear selection | Contextual |
| `F5` or `Ctrl+R` | Refresh devices / rescan action prompt | Devices screen |
| `Ctrl+Z` | Undo last reversible operation | Global when focus is not in a text field |
| `Tab` / `Shift+Tab` | Move focus through landmarks and controls | Global |
| `Delete` | Move selected items to Trash (opens plan confirmation) | Library with selection |

- Do not assign a shortcut that immediately executes a destructive irreversible action.
- Display shortcuts in tooltips and command palette with `<kbd>` styling: `12px` mono, 1 px
  border, 2 px radius, `2px 5px` padding.
- On non-US keyboard layouts, show platform-respecting labels; if a shortcut conflicts, the
  menu/tooltip reflects the effective binding.

### 6.5 Pointer, menus, and focus

- Hover states are visible but never required to discover an action; every action is reachable
  by keyboard and visible in a toolbar, menu, or detail pane.
- Context menus on table rows are an optional accelerator only; never the only location for an
  action. Menu items mirror toolbar wording.
- Double-click on a ROM row may open/focus the detail pane; it never launches an external app
  or executes a write.
- Focus order follows visual order: app header → rail → page header actions → content →
  detail pane → status bar. Opening a modal moves focus into it and returns focus to the
  invoking control on close. If the invoking control no longer exists, focus returns to the
  page heading.
- Tooltips appear after 400 ms on hover and immediately on keyboard focus; hide on `Esc` or
  blur. Essential information is never tooltip-only.

---

## 7. Voice, content, and data formatting

### 7.1 Voice principles

- **Direct:** say what happened and what to do next. No filler, no "Oops", no exclamation
  marks.
- **Plain:** use everyday nouns with one precise technical term where needed. Say `SD card`,
  not `removable block device`; say `trash`, not `soft-delete container`.
- **Calm under failure:** errors don't apologise repeatedly or blame the user. State the
  problem, the consequence, and the recovery path.
- **Specific:** show real names, paths, counts, and sizes instead of "something went wrong".
- **Consistent:** one name per concept across UI, docs, errors, and History. Verbs stay
  consistent across button, progress, and result.

### 7.2 Terminology glossary

| Term | Use | Do not use |
|---|---|---|
| SD card | Physical card or detected removable device in user copy | Memory card, flash drive, disk (except actual disk paths) |
| Volume | Mounted partition/volume on the card | Drive letter, mount |
| Device | Removable block device (e.g. `/dev/sdb`) | Peripheral, hardware |
| Profile | OS profile (ArkOS, EmuELEC, muOS, Batocera, Knulli) | Theme, skin, distro (unless quoting OS docs) |
| Library | The scanned collection on the card | Catalog, database, collection |
| System | Emulated console family (GBA, PlayStation, SNES) | Platform, console (in UI; "system" in data) |
| ROM | A game file or multi-file set | Game when referring to files/operations; "game" is acceptable in metadata titles |
| BIOS | Required firmware file(s) for a system | Firmware (unless the file is firmware; be consistent) |
| Emulator | Configured emulator command/entry from OS config | Core only (unless the profile command uses a core library) |
| Scan | Read-only inventory pass | Import, sync |
| Read-only | Access mode that cannot modify the card | Locked, protected (as standalone label) |
| Trash | Recoverable `.r36tools/trash` area on the card | Deleted, recycle bin, garbage |
| Operation | Planned change executed by R36Tools | Task, job, transaction (except queue internals) |
| Queue | Running and waiting operations | Job list |
| History | Audit log of operations | Log, activity (in UI) |
| DAT | No-Intro/Redump catalog file | Database (except "DAT file") |
| Metadata | Artwork, descriptions, and fields written to `gamelist.xml` | Scrape (in UI; "ScreenScraper" as provider) |
| Flash | Write an image to an SD card | Burn, image (as verb) |
| Image | OS image file (`.img`, `.img.gz`, `.img.xz`) | Firmware, ROM |
| Factory reset | Erase card or flash image using reinforced confirmation | Clean, wipe (as primary action labels) |

Brand names: `R36S`, `R36H`, `R36 Max`, `ArkOS`, `EmuELEC`, `muOS`, `Batocera`, `Knulli`,
`ScreenScraper`, `EmulationStation`, `No-Intro`, `Redump`. Keep the casing exactly as shown.

### 7.3 Capitalisation and punctuation

- Sentence case for headings, buttons, labels, chips, tabs, menu items, and descriptions:
  `Scan SD card`, `Move to Trash`, `Read-only`, `High confidence`.
- Uppercase only for `micro` reference labels and monograms: `VOL 01`, `SYS GBA`, `ARK`.
- Use the serial comma in English lists. Use an em dash (`—`) sparingly; prefer a colon or
  parentheses when clearer.
- Ellipsis character `…` in progress/loading labels (`Waiting for authorization…`), never three
  periods.
- Button labels never end with an ellipsis; ellipsis in a menu item indicates a dialog follows
  (`Edit credentials…`), not an in-progress action.
- Avoid exclamation marks entirely. Avoid emoji. Avoid anthropomorphising the app ("I couldn't
  find…"); use the UI as subject ("R36Tools could not find…") or impersonal phrasing.

### 7.4 Actions and results

Keep vocabulary consistent across the flow:

| Action label | Progress | Success result | Error/empty guidance |
|---|---|---|---|
| `Find SD` | `Looking for SD cards…` | `No SD cards found` / list | `Insert a card into the reader and try again.` |
| `Scan SD card` | `Scanning <card name>…` | `Scan complete` | `The scan could not finish. Check the card and try again.` |
| `Cancel scan` | `Stopping after the current file…` | `Scan cancelled` | `The scan did not stop cleanly. Check the card before retrying.` |
| `Add ROMs` | `Adding 12 ROMs…` | `Added 12 ROMs` | `Some ROMs could not be added. View details.` |
| `Move to Trash` | `Moving 3 items to Trash…` | `Moved 3 items to Trash` | `Some items could not be moved. View details.` |
| `Restore` | `Restoring game.cue…` | `Restored game.cue` | `Could not restore game.cue. The destination is occupied.` |
| `Rename by DAT` | `Renaming 12 ROMs…` | `Renamed 12 ROMs` | `No ROMs matched the selected DAT.` |
| `Convert to CHD` | `Converting disc1.cue…` | `Converted 1 ROM to CHD` | `chdman is not configured. Choose its path in Settings.` |
| `Erase and flash` | `Flashing /dev/sdb…` | `SD card flashed` | `Flashing stopped. The card may be incomplete. Do not remove it until cleanup finishes.` |

- Status labels use the same noun as the action (`Move to Trash` → `Moved to Trash`; `Back up`
  → `Backup complete`).
- Destructive button labels name the object when ambiguity exists: `Delete permanently`,
  `Erase SD card`, `Empty trash`. Avoid bare `Delete` in dialogs with mixed objects.
- Questions for confirmation are direct: `Move 3 items to Trash?` not `Are you sure you want
  to proceed?`.

### 7.5 Error and empty-state copy formula

**Error = what happened + consequence + next step.** Don't blame the user, don't use vague
"unknown error".

Examples:

- `Could not mount /dev/sdb1. The card may have been removed. Reconnect it and try again.`
- `Authorization was cancelled. No changes were made to the SD card.`
- `This card does not clearly match one OS profile. Choose a profile before writing.`
- `The SD card was disconnected before the scan finished.`
- `Could not write gamelist.xml. Check that the card is not read-only and try again.`
- `No supported operating system was recognized on this card. Confirm the profile manually
  or choose another SD card.`

**Empty states = what is missing + what to do.** Title is a short statement; body is one or
two lines; action is the next step.

- `No SD cards found` / `Insert a card into the reader and click Find SD.` / `Find SD`
- `No ROMs in this system` / `Add ROMs or check that the system folder exists on the SD card.`
  / `Add ROMs`
- `Trash is empty` / `Items moved to Trash will appear here.`
- `No operations running` / `Operations you start will appear here.` / `Go to Devices`
- `No BIOS files required` / `This profile does not list required BIOS files for its systems.`

**Warnings = present state + why it matters + option.** Example: `2 required BIOS files are
missing` / `Place the files in bios/ on the SD card. R36Tools never downloads BIOS files.`

### 7.6 Number, date, path, and hash formatting

- **File sizes:** binary units `B`, `KB`, `MB`, `GB`, `TB` (`1 KB = 1024 B`). Under 1 KB show
  whole bytes (`512 B`). In dense table cells show one decimal for values under 10 (`1.4 GB`)
  and whole numbers with thousands separators from 10 upward (`842 MB`, `119 GB`). In capacity
  meters, progress text, plan summaries, and detail facts keep one decimal for values of at
  least one unit (`42.1 GB used of 119.2 GB`, `77.1 GB free`, `1.2 GB freed`). Use a
  non-breaking space between value and unit. In tables, align right with tabular numerals.
- **Counts:** thousands separators with commas in English (`14,208 ROMs`, `1,204 files`). Count
  labels singular/plural correctly (`1 ROM`, `2 ROMs`). Use `No` only in fixed labels like
  `No BIOS required`; otherwise `0 ROMs`.
- **Dates and times:** local timezone, display `25 Dec 2026 · 21:42` in tables/captions
  (day, short month, year, middle dot, 24-hour time). Detail panes and tooltips show ISO 8601
  with offset: `2026-12-25T21:42:08-05:00`. Never use ambiguous `12/25/26`.
- **Paths:** show SD-relative paths in the UI without the internal virtual volume prefix
  (`roms/psx/game.cue`, `bios/`), set in mono. Device paths (`/dev/sdb1`) include the leading
  slash in mono. Use middle truncation in tables; full path in tooltip/detail. Copy actions
  copy the exact full path currently displayed in the detail pane (SD-relative by default,
  device path for device settings). Never expose internal virtual paths like `vol0/` to users.
- **Hashes:** labels `CRC32`, `MD5`, `SHA-1`, lowercase hexadecimal, wrap anywhere in detail
  (`word-break: break-all`) and offer a copy icon button with accessible label
  `Copy SHA-1 hash`. Do not abbreviate hashes without a tooltip.
- **Confidence:** always text label plus pips; if numeric score is shown, format `score 4` in
  mono caption and never replace the label.
- **Boolean/status:** use explicit labels (`Read-only`, `Mounted`, `Not scanned yet`,
  `Unverifiable`), not symbols alone.
- **Keyboard shortcuts:** render as `<kbd>Ctrl</kbd>+<kbd>K</kbd>` in help/tooltips; in prose
  menu labels write `Ctrl+K`.

### 7.7 Safety copy for elevated and destructive actions

- **Mount/elevation prompt context:** `R36Tools needs administrator permission to mount this
  SD card in read-only mode.` (for reads). For writes: `R36Tools needs administrator permission
  to mount this SD card and apply the planned changes.`
- **Read-only callout:** `Read-only scan. R36Tools will not write to this SD card.`
- **Trash confirmation:** `Move 3 items to Trash?` / `The items will be moved to
  .r36tools/trash on this SD card. You can restore them from History → Trash.`
- **Doubtful profile:** `This card does not match a single OS profile. Read-only mode is active
  until you confirm a profile.` / `Choose profile`
- **Reinforced erase:** `Erase SD card?` / `This deletes all partitions and data on /dev/sdb
  (R36S SD Card, 119.2 GB). This cannot be undone.` Control label: `Type /dev/sdb to confirm`.
  Checkbox: `I understand this erases all data on the selected SD card.` Button:
  `Erase SD card`.
- **Flash verify failure:** `Verification failed. The card may be incomplete. Reinsert the card
  and flash the image again.` No generic "Something went wrong".

---

## 8. Accessibility and inclusive design

### 8.1 Commitment and target

R36Tools targets **WCAG 2.2 Level AA** for every part of the interface it controls. The native
Linux title bar, native file pickers, and the polkit authorization dialog belong to the desktop
environment; the application MUST NOT imitate them. Accessibility is implemented in the HTML,
CSS, and TypeScript of the application itself; no accessibility overlay or separate accessible
mode is permitted.

The verification baseline is **WebKitGTK** (the engine Tauri uses on Linux) with **Orca** over
AT-SPI on GNOME, tested in both dark and light themes with the keyboard alone. Manual
verification runs on at least one Debian/Ubuntu LTS release and one Fedora release supported by
Tauri 2.

### 8.2 Keyboard, focus, and zoom

**Keyboard access**

- Every interactive control and every workflow, including scanning, cancelling, opening plans,
  resolving conflicts, emptying Trash, and editing Settings, MUST be operable with the keyboard
  alone.
- The first focusable element in the document is a skip link: `Skip to main content`. It is
  visually hidden until focused, then appears at the top-left over the header.
- Focus order follows visual order: app header → test-pad rail → page header actions → main
  content (including its tabs and tables) → detail pane → status bar. A modal dialog makes
  everything behind it inert and traps focus.
- No keyboard traps exist outside modal dialogs. `Esc` closes the topmost overlay or popover;
  focus returns to the element that opened it.
- Arrow-key navigation is provided in composite widgets (rail, tabs, menus, select, table rows)
  using roving `tabindex`. `Home` and `End` move to the first and last item. Entering a table
  with `Tab` focuses the table region; arrow keys move the active row; `Enter` focuses the row
  action or detail pane.
- Single-key shortcuts such as `/` MUST NOT fire while focus is inside a text field or when a
  modifier key is held. Shortcut behavior is listed in §6.4.

**Focus indicator**

- Focus is never hidden. Components MUST NOT set `outline: none` without an equivalent,
  always-visible replacement.
- Keyboard focus uses the `:focus-visible` selector with a `2px` solid `--color-focus` outline,
  `2px` offset, and at least a `2px` corner radius on the ring where the platform supports it.
  This ring is used on dark and light themes, including buttons, table rows, checkboxes, rail
  pads, and chamfered panels.
- For a solid amber primary button, the `2px` offset creates a surface-coloured gap so the
  focus ring is distinguishable from the amber fill. For chamfered focusable cards, apply the
  focus ring to an unclipped wrapper so `clip-path` never cuts it off.
- Hover and focus may share a surface change, but focus MUST keep the visible ring. Focus is
  never indicated by colour alone.

**Focus management**

- Opening a modal moves focus to its first meaningful control: `Cancel` for destructive plans,
  the primary action for non-destructive plans, or the first form field for data-entry dialogs.
- Closing a modal or sheet returns focus to the invoking control. If that control no longer
  exists, focus moves to the page heading (`tabindex="-1"`), never to `document.body`.
- Changing tabs moves focus into the new tab panel only if the user activated the tab from the
  keyboard; the tab itself remains reachable with `Shift+Tab`.
- When a row is removed (for example after moving to Trash), focus moves to the next row, or to
  the previous row if it was last, or to the table caption/empty state if the table is now
  empty.
- When an operation completes, focus does not jump unexpectedly. The result is announced in
  the live region (§8.4) and a visible result message or updated heading receives focus only if
  the user is already inside that panel.
- After a catalog filter or search changes the result count, keep focus in the search field and
  announce the new count; do not move focus to the first result.

**Zoom and compact reflow**

At 200% zoom on a `960 × 640 px` window the CSS viewport is `480 × 320 px`. The following
compact reflow rules apply below `960 px` CSS width (triggered by zoom, never by shrinking the
window below its minimum):

- The test-pad rail narrows to `56px`; pad labels are visually hidden but remain available as
  accessible names and tooltips. The app header narrows to `48px`; the command button collapses
  to an icon button with tooltip and accessible name.
- Page padding drops to `16px`; the 12-column grid becomes a single column; the toolbar and
  page actions wrap onto additional lines without clipping labels.
- The systems sidebar becomes the `System: All ▾` select in the toolbar; the detail pane becomes
  a full-content overlay sheet with a visible close button and predictable return focus.
- Tables scroll horizontally inside their own container and keep the name column sticky. Do not
  reduce text size, hide essential columns, or clip controls to make the table fit.
- Mono paths and hashes wrap anywhere (`overflow-wrap: anywhere`) in detail views; never rely on
  a fixed-height text box. Body text reflows at 200% without loss of content or functionality.
- Do not use horizontal page scrolling to compensate for a fixed-width layout. A focused control
  scrolled into view MUST NOT be hidden under a sticky header, footer, or toast;
  `scroll-margin-block` covers sticky regions.

**Text spacing and resizing**

- Text is sized in `rem` and line heights are relative, so browser/GTK text scaling works. The
  layout tolerates increased line, letter, and word spacing without overlapping controls or
  clipping text.
- Do not use absolute positioning for text or fixed heights on text containers. Control heights
  are minimums (`min-height`), not fixed boxes that clip enlarged text.

### 8.3 Colour, contrast, and status

- Every text/background pair used by the interface MUST meet the contrast ratios in §2.2: at
  least `4.5:1` for normal text and `3:1` for large text (≥ `24px`, or ≥ `18.66px` bold).
- Non-text UI boundaries (input borders, button edges, focus rings, meter tracks, selection
  indicators) MUST meet at least `3:1` against adjacent colours where they are needed to
  identify the control or state. Decorative dividers are exempt.
- Status is never conveyed by colour alone. Every status has an icon or text, and every
  interactive state has a non-colour cue (checkbox mark, amber leading rule plus selection
  state, underline or focus ring, icon, or text).
- Read-only, selected, hovered, errors, warnings, success, and confidence states remain
  distinguishable in grayscale. Test token pairs and screenshots in grayscale before release.
- Translucent tints (`*-bg`, `--color-selection-bg`) are reinforcement only; underlying text
  contrast is calculated against the composited surface, not against the tint colour in
  isolation.
- The light theme is a supported alternate, not a simple inversion. It MUST meet the same
  contrast and status rules.
- Where `prefers-contrast: more` is supported by the platform, remove translucent status tints
  in favour of solid surfaces and stronger borders. This is progressive enhancement; it does
  not replace the contrast minimums of the default themes.

### 8.4 Semantics, names, and screen readers

**Document and landmarks**

- `<html lang="en">` is set in `index.html`. The skip link precedes the header.
- Use one `<header>`, one `<nav aria-label="Primary">` for the test-pad rail, one `<main
  id="main">`, one `<aside aria-label="Details">` when the detail pane is present, and one
  `<footer>` for the status bar. Dialogs are rendered at the document root, not nested inside
  landmarks.
- Each screen has one `<h1>` (the page title). Section headings use `<h2>` and card/group
  headings use `<h3>` in visual order. Do not choose heading levels for size; use type styles.

**Names and descriptions**

- Every button, link, checkbox, toggle, field, meter, and region has an accessible name.
  Icon-only buttons use `aria-label` and a visible tooltip; their name describes the action
  (`Refresh devices`, not `Refresh icon`).
- Repeated actions inside repeated cards (for example, multiple `Scan SD card` buttons) MUST
  have unique accessible names that include the item context, for example
  `aria-label="Scan SD card: R36S SD Card"` or `aria-describedby` referencing the card title.
  Visible text stays unchanged.
- Decorative icons and the dot-grid background use `aria-hidden="true"`. Status icons are
  hidden and the adjacent status text is the accessible label; icon-only controls are the
  exception because the icon is their only visible label and they carry `aria-label`.
- Tooltips are associated with their trigger via `aria-describedby` when the tooltip contains
  information not already in the visible label or name. Tooltips are never the only place where
  essential information exists, because screen readers and keyboard users must receive it.

**Tables, lists, and selection**

- ROMs, BIOS, emulators, history, and Trash use native `<table>` semantics with a `<caption>`
  (visually hidden if the page heading already names it), `<thead>`, `<th scope="col">`, and
  `aria-sort` on the sorted column. Do not replace tables with `<div>` grids.
- Checkboxes have accessible names that include the row title: `Select Advance Wars`,
  `Select Metal Gear Solid`. Header checkboxes are named `Select all visible ROMs`. Selection
  changes are announced through a polite live region (`3 items selected`).
- The bulk selection toolbar has `role="toolbar"` only if it implements roving arrow-key
  navigation; otherwise it is a normal labelled region.
- Virtualized tables keep `aria-rowcount` equal to the total row count and set `aria-rowindex`
  on rendered rows (including the header as row 1). Keyboard selection and screen-reader
  browsing never point to a row that is not rendered; scrolling triggered by focus renders the
  row before focus lands.
- Progress steppers are ordered lists (`<ol>`), not buttons. Status text in each step is
  readable as plain text. A stepper's active step is indicated with text, not only an amber
  ring.

**Dialogs and overlays**

- Modal dialogs use `role="dialog"` and `aria-modal="true"`, with `aria-labelledby` referencing
  the title and `aria-describedby` referencing the context or consequence summary. The dialog
  title receives focus only when it carries `tabindex="-1"` and no interactive control should
  start focused; otherwise focus starts on the control defined in §8.2.
- The background is inert while a modal is open. The backdrop is not a close button by itself
  for destructive plans; `Cancel` is always a labelled button. `Esc` closes unless an
  operation is running; while running, the dialog explains why it cannot be dismissed.
- Toasts and popovers are not dialogs. Toasts use a live region and pause auto-dismiss on hover
  and focus. A toast never traps focus. Destructive or recoverable failures always have a
  persistent callout or dialog, not only a toast.
- A side sheet on compact layouts behaves as a modal dialog: focus is trapped, background is
  inert, and focus returns to the control that opened it when closed.

**Live regions and announcements**

- The status bar contains a visually hidden live region (`role="status"`,
  `aria-live="polite"`, `aria-atomic="true"`). It receives concise state changes: scan started,
  progress milestones, scan completed, operation cancelled, operation failed, authorization
  required.
- During scanning or an operation, do not announce every file or every percent. Coalesce
  progress text and update the live region at most about once per second or at meaningful
  milestones/changes of phase. The visual progress bar updates more frequently.
- Errors that require action use `role="alert"` once and keep a persistent callout in the page.
  Do not announce the same error twice from both a toast and a status message.
- Determinate progress uses `role="progressbar"` with `aria-valuemin`, `aria-valuemax`,
  `aria-valuenow`, and an `aria-valuetext` such as `46 percent, 3 of 7 stages complete`.
  Indeterminate progress omits `aria-valuenow` and has `aria-valuetext="Working"`. The visible
  percentage remains real data from the core; never fabricate progress for a screen reader
  either.
- Capacity and confidence meters expose text equivalents: `role="meter"` for capacity with
  `aria-valuetext="42.1 GB used of 119.2 GB"`, and a labelled text plus `role="img"` or a
  definition-list-style description for the confidence pips.

**Reading order and visual order**

- The DOM order matches the reading and focus order. CSS grid may position the detail pane on
  the right, but its DOM position follows the main list so screen readers hear the list and
  row actions before the detail content. The page header precedes tabs and content.
- When the detail pane opens as an overlay on compact layouts, place it at the end of the
  content and return focus to the selected row when closed.

### 8.5 Forms, errors, and credentials

- Every input, select, and textarea has a persistent visible `<label for>`. Placeholder text is
  an example only and never the accessible name. Helper text and error text are linked with
  `aria-describedby`; invalid fields set `aria-invalid="true"`.
- Validation runs on blur or save, not while the user is typing a path. On save with errors,
  focus moves to the first invalid field and its error message; an error summary appears at
  the top of the form when more than one field is invalid.
- Error messages use the formula in §7.5 and explain how to fix the value. Do not rely on a red
  border alone; include an alert icon and text.
- Disabled controls that block an action because of a problem in another part of the screen
  reference that explanation with `aria-describedby` or have an adjacent visible reason. Never
  render an unexplained disabled primary button.
- ScreenScraper password fields are `<input type="password">` with `autocomplete="off"` (never
  prefilled, never echoed, never included in logs or error text). There is no "show password"
  toggle; the saved status is announced as `Stored in system keyring` or `Session only`, not
  the value. Username fields use `autocomplete="username"`.
- Connection test results and save confirmations are announced in the live region and remain
  visible next to the control. They are not only a toast.
- Drag-and-drop is always paired with a keyboard-accessible button that opens the native file
  picker, and the dropzone has a visible label and instructions. Dropping the same files through
  the picker produces the same plan preview.

### 8.6 Motion and vestibular safety

- The reduced-motion behavior in §2.6 is mandatory. When `prefers-reduced-motion: reduce` is
  active, transitions and animations are removed rather than shortened to a flash, the
  indeterminate progress sweep is static, and no view transition plays.
- Nothing flashes or strobes more than three times per second. No animation plays indefinitely
  except an indeterminate progress indicator while work is genuinely in progress.
- Moving or transforming effects are limited to the probe-contact focus state, dialog enter,
  toast enter, and progress. None are required to understand state.
- Smooth scrolling is not used for programmatic focus movement. Scroll-to-focused-element uses
  instant or auto behavior so keyboard users are not carried across the screen.

### 8.7 Accessibility acceptance protocol

Every screen and dialog is manually checked before release:

1. **Keyboard-only traversal:** complete the primary journey with keyboard only; every control
   is reachable in visual order, focus is always visible, no trap exists outside a modal, and
   `Esc` returns focus correctly.
2. **Screen reader pass with Orca:** landmarks, page title, rail navigation, tabs, tables,
   dialogs, live announcements, empty states, errors, and focus restoration are read in a
   meaningful order. Table rows announce selection state and column headers.
3. **Zoom and reflow:** at 200% zoom on a `960 × 640 px` window, complete the primary journey
   without clipped text, hidden actions, or page-level horizontal scrolling. Tables may scroll
   within their containers.
4. **Contrast and grayscale:** run the token contrast check (the ratios in §2.2 are the
   baseline) and inspect dark, light, and grayscale screenshots. Status remains clear without
   colour.
5. **Motion:** enable reduced motion and confirm no transitions or sweep animations run, while
   progress and cancellation remain understandable.
6. **Content and errors:** trigger every empty, loading, warning, and error state. Confirm each
   has text, a recovery path, and no raw helper output or stack trace.
7. **Native boundaries:** confirm the application never presents a fake password prompt or
   system dialog; the real OS title bar, file picker, and polkit dialog are used.

Accessibility failures block release of the affected screen. They are not deferred as polish.

---

## 9. Implementation guide

### 9.1 Staged delivery and Plan 1 alignment

This bible describes the target user interface for **all Phase 1 and Phase 2 requirements**. The
implementation is incremental. The existing Plan 1
(`.docs/plans/2026-12-25-r36tools-plan-1-detection-and-scanning.md`) delivers the read-only
detection and scanning slice. The following rules keep that plan aligned with the target design
without requiring unbuilt features:

- **Use the foundations now.** Plan 1 UI MUST use the tokens in §9.4, the typography and shape
  system, semantic HTML, accessible names, honest loading/error states, and the copy
  conventions in §7. The demo styling shipped with the initial scaffold is replaced, not
  extended.
- **Do not build dead navigation.** In Plan 1, the full five-destination rail is not shown
  because Library operations, Queue, History, and Settings do not yet exist. Plan 1 uses the
  app header, page content, and status bar inside the same visual frame (Probe mark, header
  type, status bar). The full test-pad rail is introduced when the destinations it lists have
  real content; never render a control that does nothing.
- **Show honest scan feedback.** The Plan 1 Tauri command returns a scan report after the work
  completes, and Tauri events and a cancel command are not wired to the UI yet. Plan 1
  therefore shows an indeterminate loading state with a clear status message (`Scanning R36S SD
  Card…`), disables conflicting actions, and keeps the UI responsive while awaiting the
  command. It MUST NOT fabricate percentages, stage counts, or a `Cancel scan` button that
  cannot cancel. When progress events and cancellation are exposed, implement §5.3 in full.
- **Stay read-only.** Plan 1 does not render write actions (`Add ROMs`, `Move to Trash`, rename,
  conversion, metadata apply) or Phase 2 hardware actions. Their components and screens are
  defined here for later plans. Do not include disabled or decorative controls for unbuilt
  actions.
- **Default theme in Plan 1.** Until the Settings screen exists, the application renders dark
  theme only. Theme resolution in §9.3 becomes active with the Settings plan.
- **View mapping in Plan 1.** The Devices list and the scan report (systems, ROMs, BIOS,
  emulators, warnings) are rendered as the read-only precursors of §5.2 and §5.4. The plan's
  report structure is preserved, but panels, status chips, tables, warnings, empty states, and
  buttons use the components in §4. Search, selection, detail panes, tabs, and bulk actions
  arrive with the fuller library view. The Plan 1 `confidence` value is a raw numeric score;
  show it only as secondary mono detail and do not derive `High`/`Medium`/`Low` labels or the
  five-pip meter in the UI until the core exposes a normalized confidence level.

A screen is complete only when it satisfies the checklist in §9.7, not merely when it renders
data.

### 9.2 Frontend structure

Plan 1 should remain simple: `index.html`, `src/main.ts`, and `src/styles.css` are the entry
points. As screens grow, split along these boundaries without moving business logic into the
frontend:

```text
index.html                  semantic app shell root, lang="en", theme bootstrap
src/main.ts                 bootstrap, view routing, event listeners, cleanup
src/styles.css              entry stylesheet; in Plan 1 holds tokens and base rules,
                            later imports the files below
src/styles/tokens.css       design tokens only (§9.4)
src/styles/base.css         reset, typography, focus, scroll, utilities
src/styles/components.css   shared components
src/styles/views.css        screen-specific layout only
src/ui/                     DOM helpers, icons, dialog primitive, formatting, copy map
src/api/                    typed wrappers around Tauri invoke/listen; DTO types
src/views/                  Devices, Scan, Library, Queue, History, Settings
src/assets/fonts/           bundled WOFF2 files and OFL licence texts
```

- Use plain TypeScript and DOM APIs; no component framework is required. If one is introduced
  later, it MUST consume the same tokens and semantic markup, and MUST NOT add a second
  component styling system.
- `src/styles.css` is the single CSS entry. When split files are introduced, import tokens
  first, then base, then components, then views. Keep token definitions and raw hex values out
  of component and view files.
- Types in `src/api/` mirror the Rust DTOs exactly (field names and optionality). Do not use
  `any`; decode or validate unknown event payloads before use.
- All filesystem, mount, helper, DAT, metadata, and history logic stays in the Rust core and
  helper. The frontend never calls `mount`, `umount`, `pkexec`, or `lsblk`; it invokes typed
  Tauri commands. Do not add direct filesystem plugins that bypass the helper confinement
  model.
- Keep modules side-effect free at import time except the explicit bootstrap in `main.ts`, so
  view cleanup (event listeners, Tauri `unlisten` handles, timers, observers) can be tested and
  performed when switching views.

### 9.3 Theme resolution and tokens

- `<html lang="en" data-theme="dark">` is the default markup. Dark is the default theme even
  when the OS reports no preference. Light is applied by setting `data-theme="light"` on the
  root element. Tokens in §9.4 switch automatically on that attribute.
- The Appearance setting has three values: `dark`, `light`, `system`. Resolve `system` with
  `window.matchMedia("(prefers-color-scheme: dark)")` and write the resolved value
  (`dark` or `light`) to `data-theme`. Subscribe to `change` and update live when the OS changes.
  Unsubscribe on teardown.
- Persist the preference in the application settings store via the core/config layer.
  `localStorage` may hold a mirror strictly for applying the theme before the backend responds;
  it is never the source of truth. If no preference exists, render dark immediately; do not
  block first paint on a backend call.
- Set `color-scheme: dark` or `color-scheme: light` with the theme so native scrollbars and form
  controls follow the palette. Never rely on the browser default focus or selection colours for
  R36Tools UI.

### 9.4 Token source

The following CSS is the canonical token block. Tokens are defined here and MUST NOT be
redefined with different values in views or components. Theme-specific shadows live with the
theme; semantic colours use the values from §2.2.

```css
/* R36Tools design tokens — colors, typography, spacing, shape, motion. */
:root {
  color-scheme: dark;

  /* Primitive palette — dark */
  --r36-void: #0B1113;
  --r36-shell-900: #121B1E;
  --r36-shell-800: #182529;
  --r36-shell-700: #203237;
  --r36-line-700: #2E444A;
  --r36-line-500: #5B7880;
  --r36-silk: #F2EFE5;
  --r36-steel-400: #A8B7B9;
  --r36-steel-500: #7F9194;
  --r36-amber: #FFB23F;
  --r36-teal: #4BD9B8;
  --r36-coral: #FF7364;
  --r36-blue: #7DB7FF;
  --r36-yellow: #F2D35B;
  --r36-accent-ink: #101719;

  /* Semantic color — dark */
  --color-bg-canvas: #0B1113;
  --color-bg-surface: #121B1E;
  --color-bg-raised: #182529;
  --color-bg-hover: #203237;
  --color-bg-inset: #0E1618;
  --color-border-subtle: #2E444A;
  --color-border-strong: #5B7880;
  --color-text-primary: #F2EFE5;
  --color-text-secondary: #A8B7B9;
  --color-text-tertiary: #7F9194;
  --color-action-bg: #FFB23F;
  --color-action-bg-hover: #FFC15A;
  --color-action-bg-pressed: #E39B2E;
  --color-action-text: #101719;
  --color-danger-fill: #FF7364;
  --color-danger-fill-hover: #FF8678;
  --color-danger-fill-pressed: #E35E52;
  --color-danger-on-fill: #101719;
  --color-accent-text: #FFB23F;
  --color-focus: #FFB23F;
  --color-success: #4BD9B8;
  --color-success-bg: rgba(75, 217, 184, 0.12);
  --color-warning: #F2D35B;
  --color-warning-bg: rgba(242, 211, 91, 0.12);
  --color-danger: #FF7364;
  --color-danger-bg: rgba(255, 115, 100, 0.12);
  --color-info: #7DB7FF;
  --color-info-bg: rgba(125, 183, 255, 0.12);
  --color-selection-bg: rgba(255, 178, 63, 0.12);
  --color-selection-rule: #FFB23F;
  --color-overlay: rgba(5, 9, 10, 0.72);

  /* Typography */
  --font-display: "Saira Condensed", "Arial Narrow", "Liberation Sans Narrow", sans-serif;
  --font-body: "Instrument Sans", "Noto Sans", "Liberation Sans", "Segoe UI", sans-serif;
  --font-mono: "Azeret Mono", "Noto Sans Mono", "DejaVu Sans Mono", monospace;

  --type-display-xl-size: 2.25rem;  --type-display-xl-line: 2.5rem;
  --type-display-l-size: 1.75rem;   --type-display-l-line: 2rem;
  --type-heading-1-size: 1.375rem;  --type-heading-1-line: 1.625rem;
  --type-heading-2-size: 1.125rem;  --type-heading-2-line: 1.375rem;
  --type-heading-3-size: 1rem;      --type-heading-3-line: 1.375rem;
  --type-body-size: 0.875rem;       --type-body-line: 1.25rem;
  --type-small-size: 0.8125rem;     --type-small-line: 1.125rem;
  --type-caption-size: 0.75rem;     --type-caption-line: 1rem;
  --type-button-size: 0.8125rem;    --type-button-line: 1rem;
  --type-data-size: 0.8125rem;      --type-data-line: 1.125rem;
  --type-micro-size: 0.6875rem;     --type-micro-line: 0.875rem;
  --tracking-micro: 0.08em;

  /* Spacing (suffix = px on the 4 px grid, plus 2 px hairline step) */
  --space-2: 2px;
  --space-4: 4px;
  --space-8: 8px;
  --space-12: 12px;
  --space-16: 16px;
  --space-20: 20px;
  --space-24: 24px;
  --space-32: 32px;
  --space-40: 40px;
  --space-48: 48px;
  --space-64: 64px;

  /* Shape */
  --radius-xs: 2px;
  --radius-sm: 4px;
  --radius-md: 6px;
  --radius-lg: 8px;
  --chamfer-sm: 8px;
  --chamfer-lg: 12px;

  /* Layout */
  --layout-rail-width: 76px;
  --layout-header-height: 52px;
  --layout-status-height: 28px;
  --layout-detail-width: 360px;
  --layout-detail-width-wide: 400px;
  --layout-content-max: 1440px;

  /* Elevation */
  --shadow-float:
    0 16px 40px rgba(0, 0, 0, 0.45),
    0 0 0 1px var(--color-border-subtle);
  --shadow-popover:
    0 8px 24px rgba(0, 0, 0, 0.4),
    0 0 0 1px var(--color-border-subtle);

  /* Motion */
  --motion-instant: 80ms;
  --motion-fast: 140ms;
  --motion-base: 200ms;
  --motion-slow: 280ms;
  --ease-standard: cubic-bezier(0.2, 0.7, 0.2, 1);
  --ease-exit: cubic-bezier(0.4, 0, 1, 1);
  --motion-progress: 1200ms linear infinite;

  /* Focus */
  --focus-ring-width: 2px;
  --focus-ring-offset: 2px;
}

:root[data-theme="light"] {
  color-scheme: light;

  /* Primitive palette — light */
  --r36-paper-100: #E9EEEA;
  --r36-paper-50: #F7F9F5;
  --r36-paper-0: #FFFFFF;
  --r36-paper-hover: #EDF3EF;
  --r36-paper-line: #C3D0CC;
  --r36-paper-line-strong: #708A86;
  --r36-graphite-900: #0E191B;
  --r36-graphite-600: #445A5E;
  --r36-graphite-500: #52676A;
  --r36-amber-ink: #8A5200;
  --r36-teal-ink: #116F5E;
  --r36-coral-ink: #B43026;
  --r36-blue-ink: #1F5EBB;
  --r36-yellow-ink: #7A5900;

  /* Semantic color — light */
  --color-bg-canvas: #E9EEEA;
  --color-bg-surface: #F7F9F5;
  --color-bg-raised: #FFFFFF;
  --color-bg-hover: #EDF3EF;
  --color-bg-inset: #DFE7E2;
  --color-border-subtle: #C3D0CC;
  --color-border-strong: #708A86;
  --color-text-primary: #0E191B;
  --color-text-secondary: #445A5E;
  --color-text-tertiary: #52676A;
  --color-action-bg: #FFB23F;
  --color-action-bg-hover: #FFBE58;
  --color-action-bg-pressed: #EFA032;
  --color-action-text: #0E191B;
  --color-danger-fill: #B43026;
  --color-danger-fill-hover: #9E2A22;
  --color-danger-fill-pressed: #8C241C;
  --color-danger-on-fill: #FFFFFF;
  --color-accent-text: #8A5200;
  --color-focus: #8A5200;
  --color-success: #116F5E;
  --color-success-bg: rgba(17, 111, 94, 0.10);
  --color-warning: #7A5900;
  --color-warning-bg: rgba(122, 89, 0, 0.10);
  --color-danger: #B43026;
  --color-danger-bg: rgba(180, 48, 38, 0.10);
  --color-info: #1F5EBB;
  --color-info-bg: rgba(31, 94, 187, 0.10);
  --color-selection-bg: rgba(138, 82, 0, 0.10);
  --color-selection-rule: #8A5200;
  --color-overlay: rgba(14, 25, 27, 0.42);

  --shadow-float:
    0 16px 40px rgba(14, 25, 27, 0.16),
    0 0 0 1px var(--color-border-subtle);
  --shadow-popover:
    0 8px 24px rgba(14, 25, 27, 0.12),
    0 0 0 1px var(--color-border-subtle);
}
```

### 9.5 CSS recipes and layout rules

**Base styles**

```css
*,
*::before,
*::after {
  box-sizing: border-box;
}

html,
body {
  margin: 0;
  height: 100%;
}

body {
  font-family: var(--font-body);
  font-size: var(--type-body-size);
  line-height: var(--type-body-line);
  color: var(--color-text-primary);
  background: var(--color-bg-canvas);
  overflow: hidden;
}

:where(a, button, input, select, textarea, summary, [tabindex]:not([tabindex="-1"])):focus-visible {
  outline: var(--focus-ring-width) solid var(--color-focus);
  outline-offset: var(--focus-ring-offset);
}

@media (prefers-reduced-motion: reduce) {
  :root {
    --motion-instant: 0ms;
    --motion-fast: 0ms;
    --motion-base: 0ms;
    --motion-slow: 0ms;
    --motion-progress: 0ms;
  }
}
```

- Under reduced motion, also set `animation: none` on the indeterminate progress sweep and show
  its static striped track; do not rely on `0ms` iteration counts. Do not condition
  `transitionend`-based logic on animations.
- Attach states with `data-*` attributes (`data-state="selected"`, `data-tone="warning"`,
  `data-density="compact"`) and style them through tokens. Avoid one-off hex values or classes
  like `.blue-text`.

**Application shell grid**

```css
.app-shell {
  display: grid;
  grid-template-columns: var(--layout-rail-width) minmax(0, 1fr);
  grid-template-rows: var(--layout-header-height) minmax(0, 1fr) var(--layout-status-height);
  grid-template-areas:
    "header header"
    "rail   main"
    "status status";
  height: 100vh;
  overflow: hidden;
}

.app-header { grid-area: header; }
.app-rail { grid-area: rail; overflow-y: auto; }
.app-content { grid-area: main; overflow: auto; scrollbar-gutter: stable; }
.status-bar { grid-area: status; }
```

- The content area is the vertical scroll container, not `body`. On the Library page, the page
  header is sticky inside this container. Use `minmax(0, 1fr)` and `min-width: 0` on grid/flex
  children to prevent long mono paths from widening the shell.
- Detail columns use `grid-template-columns: 208px minmax(0, 1fr) var(--layout-detail-width);`
  on standard widths, switching to overlay sheet behavior at `< 1120px` and on compact reflow.

**Chamfer implementation**

Use a polygon rather than an image or rounded corner trick. Keep the interactive wrapper
unclipped so focus rings are not cut off; chamfer an inner surface:

```css
.chamfer-surface {
  position: relative;
  background: var(--color-bg-surface);
  border: 1px solid var(--color-border-subtle);
  border-top-right-radius: 0;
  clip-path: polygon(
    0 0,
    calc(100% - var(--chamfer-sm)) 0,
    100% var(--chamfer-sm),
    100% 100%,
    0 100%
  );
}
```

- Because `clip-path` removes the rectangular border on the diagonal edge, add a `1px` diagonal
  keyline with a pseudo-element of length `calc(var(--chamfer-sm) * 1.414)` rotated 45°,
  positioned at the cut, using `--color-border-subtle`. The same recipe uses `--chamfer-lg` for
  dialogs. If a platform cannot render `clip-path`, fall back to a `6px` radius and keep the
  same padding/safe area.
- Do not put `clip-path` directly on a focusable control. Apply it to the visual surface inside
  the button/link/card wrapper.
- Content padding must keep text and controls clear of the diagonal; test with long titles and
  200% zoom.

**Data tables**

- Use `border-collapse: separate; border-spacing: 0;` with sticky `thead` (`position: sticky;
  top: 0; z-index: 1; background: var(--color-bg-surface)`). Avoid `overflow: hidden` on the
  table wrapper that would break sticky positioning.
- Rows have a bottom hairline; no zebra striping. Use `font-variant-numeric: tabular-nums` for
  all numeric cells and mono data. Virtualize above 500 rows while preserving row heights and
  keyboard focus; do not recreate the entire table DOM on scroll.

**Compact reflow**

```css
@media (max-width: 959px) {
  :root {
    --layout-rail-width: 56px;
    --layout-header-height: 48px;
  }
  /* visually hide rail labels but keep accessible names and tooltips */
  /* single-column page layout, overlay detail sheet, table container scrolling */
}
```

This media query is for zoom-induced compact layouts as described in §8.2. The window minimum
remains `960 × 640 px` at 100% zoom; do not add UI that only exists below that window size.

**WebKitGTK compatibility**

- Target the WebKitGTK version shipped by supported Tauri 2 Linux distributions. CSS custom
  properties, Grid, Flexbox, `clip-path: polygon()`, `:focus-visible`, `prefers-reduced-motion`,
  and `prefers-color-scheme` are the baseline.
- Do not depend on CSS nesting, `:has()`, `color-mix()`, container queries, view transitions, or
  `backdrop-filter` for core layout or state. If used, they are progressive enhancement only and
  must have a working fallback.
- Dialog behavior, focus trapping, and roving tabindex must be implemented and tested
  explicitly. Native `<dialog>` may be used only after confirming the minimum WebKitGTK version
  supports the required modal and focus behavior; the visual and accessibility acceptance
  criteria stay the same either way.
- Verify builds in `npm run tauri dev` on WebKitGTK, not only in a Chromium browser. Tauri's
  production build uses `npm run build` and WebKitGTK.

### 9.6 Tauri bridge, state, and security

**Commands and events**

- The frontend calls only typed Tauri commands exposed by `src-tauri/src/commands.rs`; each
  command delegates to `r36-core` and returns structured data. Current Plan 1 commands are
  `list_devices` and `scan_device`. Do not add shell or filesystem commands from the frontend.
- Wrap invocations in `src/api/` functions with typed request/response signatures. Keep command
  names and DTO fields explicit. When the backend adds progress and cancellation, the API module
  owns the `listen`/`unlisten` lifecycle and exposes a subscription that the view can tear down.
- Event names are namespaced by domain and operation, for example `scan:progress`,
  `operation:progress`, and `operation:finished`. Every progress event carries the operation or
  device id; the UI ignores events that do not match the active request. Never update the wrong
  card or operation because of a late event from a previous run.
- Global shortcuts are bound in the app shell and respect the focus rules in §6.4. Call
  `preventDefault()` for `F5`/`Ctrl+R` when they are bound to refresh devices, and do not bind
  shortcuts that trigger a WebView reload or navigation.
- Coalesce high-frequency progress events before touching the DOM (for example, at most one
  visual update per animation frame or per 100 ms) and update the live region less often (§8.4).
  Preserve monotonic progress; ignore a lower value for the same phase and operation.
- The UI is not optimistic for writes. After a command resolves or an operation finishes, reload
  the affected library/device/history data from the core and treat that as the truth. A
  successful helper call alone never proves the card state has changed; rely on the returned
  state and events.
- Cleanup: every `listen` returns an unlisten function; store and call it when the view unmounts
  or the device changes. Every `setInterval`/`requestAnimationFrame` is cancelled on teardown.

**Error handling**

- Plan 1 commands currently return errors as strings. The UI MUST NOT display raw helper stderr,
  stack traces, or unformatted command errors as the primary message. Pass the error through a
  central mapper that produces the copy pattern in §7.5 and, when available, shows technical
  detail only in a collapsible `Diagnostics` disclosure in mono text.
- When error DTOs with codes are introduced, map `code` to the user-facing message in one copy
  module, and keep the original message for diagnostics only. Do not scatter error strings
  across view files.
- Preserve user input and current views on failure. Keep the device selected and offer a clear
  next step (`Try again`, `Back to Devices`, `Choose another profile`).
- Cancellation and authorization denial are normal outcomes, not crashes: show the neutral or
  warning copy in §7.7, never a red error screen.

**Security in the WebView**

- Render all user-controlled values (ROM titles, file names, paths, labels, metadata, error
  details) with `textContent` or DOM node creation, never `innerHTML`, `insertAdjacentHTML`, or
  template-string HTML. A ROM filename can contain markup characters; it is data, not markup.
- Never expose the helper socket path, mount root, or arbitrary command execution to the
  frontend. The UI sends typed intents (`scan_device`, later `move_to_trash` with a plan id and
  confirmation token); the helper revalidates device identity, paths, and mount boundaries.
- Never draw a password prompt or imitate polkit. Explain why elevation is needed (§7.7) and let
  the OS dialog own authentication. Do not read or log ScreenScraper credentials; the UI only
  displays configured/not configured and session status.
- Do not load remote fonts, scripts, styles, images, or icons. Fonts are bundled locally; icons
  are local inline SVG. External documentation links, if any, open through the permitted opener
  flow with a fixed allowlist, never arbitrary URLs constructed from user data.
- Do not add Tauri permissions for unrestricted shell or filesystem access. The existing
  minimal capability set is the baseline; new commands must be intentional, typed, and covered
  by core/helper tests.

**Formatting and copy modules**

- Implement §7.6 formatting as pure functions in `src/ui/format.ts`: binary file sizes with
  non-breaking space, English thousands separators, singular/plural counts, `25 Dec 2026 ·
  21:42` local timestamps, ISO 8601 detail timestamps, middle-truncated paths, and full hash
  strings. Use explicit locale formatting (`en-GB` for day-month-year display, `en-US` for
  comma grouping) or manual formatting; do not inherit an arbitrary OS locale for English UI
  copy.
- User-facing strings live in view templates or a typed copy module, following §7. Never build
  sentence grammar by concatenating translated fragments; compose complete sentences around
  dynamic values or use placeholders with explicit formatting.
- Provide accessible names alongside visible labels for repeated actions and icon buttons. Keep
  `aria-label` text consistent with the visible label plus context (`Scan SD card: R36S SD
  Card`).

**Large libraries and performance**

- Virtualize tables above 500 rows. Debounce search input by `150ms`; filter in memory only over
  the loaded library snapshot or query the core, whichever the plan specifies, without blocking
  the UI thread. Show a busy state if filtering takes longer than one frame and cancel stale
  filter work.
- Update the list by stable ROM id, not by index, so virtualization and selection survive
  filtering and sorting. Do not re-render the detail pane on unrelated table scrolls.
- Use `requestAnimationFrame` for progress bar width/transform updates; keep dynamic numeric
  text in mono/tabular styles to avoid layout jitter. Do not animate layout properties (width,
  height, top, left) except the progress indicator's transform/width according to §2.6.

### 9.7 Verification and definition of done

Automated checks for every frontend change:

- `npm run build` completes without TypeScript or Vite errors.
- `cargo check --workspace` and the relevant Rust test suites pass when the UI change touches
  commands or DTOs. (The Rust workspace tests belong to the implementation plans.)
- Formatting/contrast checks: the token pair ratios in §2.2 remain valid after any token edit.
  If a token changes, update the table and the CSS block together; do not merge a one-off hex
  override in a component.
- Manual verification in `npm run tauri dev` on WebKitGTK includes: first load, empty state,
  loading state, success, error, keyboard traversal of the view, theme switch, reduced-motion
  check, and 200% zoom. For Plan 1, verify the read-only scan on a real SD card as required by
  the plan without mounting it in write mode.

A view is **done** only when all of these are true:

- It uses semantic tokens from §9.4 and has no raw hex, ad-hoc rgba, or copied style values.
- It matches the screen blueprint in §5 and the component rules in §4, or a documented
  deviation is approved in this bible.
- It implements empty, loading, warning, and error states, not just the happy path.
- It is fully keyboard operable with visible focus and correct focus restoration.
- It has accessible names, live announcements where needed, and verified contrast in both
  themes.
- All copy follows §7: English, sentence case, consistent verbs, concrete counts and paths, no
  emoji or exclamation marks.
- It shows the right actions for its phase: no dead controls, no unbuilt destructive actions,
  no fake progress, and no unprotected writes.
- It has been checked at `960 × 640 px`, at `1280 × 800 px`, and at 200% zoom, with reduced
  motion and both themes.

---

## 10. Governance, traceability, and review

### 10.1 Requirement traceability

| Requirement | Primary design coverage |
|---|---|
| FR-01 SD selection | §4.6 Device card, §5.2 Devices, §7.5 errors |
| FR-02 OS detection and manual profile | §4.5 confidence meter & profile badge, §4.6 device card profile row, §5.4 Library header, §6.1 profile uncertainty, §7.7 profile copy |
| FR-03 ROM and multi-file inventory | §3.4 tables, §4.7 ROM table & detail, §5.4 ROMs tab, §7.6 formatting |
| FR-04 BIOS status | §4.7 BIOS checklist, §5.4 BIOS tab, §7.5 warning copy |
| FR-05 Emulator configuration | §4.7 Emulator list, §5.4 Emulators tab, §7.5 callout and warning copy |
| FR-06 Progress and cancellation | §2.6 motion, §4.5 progress & stepper, §5.3 Scan view, §6.1 cancellation, §9.1 honest loading state |
| FR-07 Add ROMs | §4.3 file picker/dropzone, §5.5 plan dialog, §6.2 Add ROMs flow |
| FR-08 Conflict resolution | §4.8 plan dialog, §5.5 change list, §6.2 Add ROMs flow |
| FR-09 Move to Trash | §3.3 destructive confirmation, §5.7 Trash tab, §6.2 Trash flow, §7.7 safety copy |
| FR-10 Restore from Trash | §5.7 Trash tab, §6.2 Trash flow |
| FR-11 DAT rename | §4.8 plan dialog, §5.5, §6.2 Rename by DAT flow, §5.8 Settings metadata tools |
| FR-12 Multi-disc grouping | §5.4 selection toolbar, §6.2 Multi-disc grouping flow |
| FR-13 CHD conversion | §5.6 Queue, §6.2 CHD conversion flow, §5.8 `chdman` setting |
| FR-14 ScreenScraper metadata | §5.8 Settings, §6.2 metadata flow, §8.5 credentials and forms |
| FR-15 History and undo | §4.8 History rows, §5.7 History tab, §6.2 History and undo flow |
| FR-16 Views | §3.2 application shell, §3.3 page structure, §5 all screen blueprints, §9.1 staged shell |
| FR-17 Language | Document metadata (`Interface language: English`), §7 voice and copy, §9.7 checklist |
| FR-18 Confirmations | §3.3 dialogs and reinforced confirmation, §4.8 plan dialog, §5.5, §5.9, §6.1 |
| FR-20 Device information | §5.9 Device details/diagnostics |
| FR-21 Installed OS detection | §5.2, §5.4, §5.9 |
| FR-22 Full backup | §5.9 Backup and restore, §6.3 full backup flow |
| FR-23 Lightweight backup | §5.9 Backup and restore, §6.3 lightweight backup flow |
| FR-24 Create/flash from image | §5.9 Flash SD card wizard, §6.3 restore/flash flow, §7.7 flash copy |
| FR-25 Factory reset | §5.9 Factory reset, §6.3 factory reset flow, §7.7 reinforced erase copy |
| FR-26 Device protection | §6.1 privilege and cancellation rules, §5.9 flashing safeguards, §7.7 failure copy, §9.6 security in the WebView |

### 10.2 Change control

- **Precedence:** the requirements specification
  (`.docs/specs/2026-12-25-r36tools-design.md`) governs behavior, architecture, and security;
  this bible governs visual identity, interaction patterns, copy, and UI quality; implementation
  plans govern delivery order. If they conflict, stop and resolve the conflict in the
  documents before merging UI work.
- **Adding or changing a pattern:** update the relevant section here in the same change as the
  implementation, including token definitions, all states, keyboard behavior, accessibility
  notes, and copy. A new component without a spec entry is incomplete.
- **Design review gate:** every UI pull request includes screenshots in dark and light themes,
  a keyboard walkthrough of the new or changed flow, confirmation of 200% zoom and reduced
  motion behavior, and a note on which FRs are affected. Reviewers verify the checklist in
  §9.7 and the accessibility protocol in §8.7.
- **Token changes:** semantic token names are stable API. Rename only with a migration across
  CSS and docs; never silently change a token's meaning. Contrast changes require recalculating
  the table in §2.2 and updating §9.4 in the same commit.
- **Copy changes:** maintain the glossary in §7.2. If a new concept needs a label, add it to
  the glossary and reuse the same noun in buttons, progress, results, errors, and History.

### 10.3 Version history

| Version | Date | Change |
|---|---|---|
| 1.0 | 2026-12-25 | Initial design bible: Bench & Shell identity, tokens, components, screen blueprints for Phase 1 and Phase 2, interaction flows, voice, accessibility, and Tauri implementation guide. |
| 1.1 | 2027-01-01 | Phase 4 trash rule fixed: deleting a ROM moves its associated multimedia files to Trash with it, restore returns both, permanent deletion removes both. |

