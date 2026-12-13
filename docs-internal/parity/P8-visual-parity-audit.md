# P8 visual/layout parity audit (GPUI port vs Iced)

- **Status:** complete; static, read-only audit. No product code changed and no `cargo` command was run.
- **Date:** 2026-12-13.
- **Baseline:** `main` at `20027dd` (the merge that includes PR #288/`p8-06/dead-seam-cleanup`). Line numbers are from this tree; the dead-code audit's `11e1021` line numbers may drift by a few lines.
- **Scope:** visual, layout and interaction-affordance parity between the GPUI port (`crates/app/src/**`) and the Iced original (`ui/src/**`, `src/app/**`, `NeverLiieIcedWidgets/src/**`). Backend, pipeline, persistence, architecture and performance differences are out of scope unless they surface as a missing or different UI state.
- **Method:** 26 read-only subagent audits, each comparing one surface element-by-element against both the Iced view code and the `UiState` getters that feed it, then a reachability pass over `ui/src/event.rs` and three cross-surface passes (theme, widgets, feedback states). Findings were merged across agents; duplicates are recorded once.
- **Dedupe:** this report excludes items already tracked in `P8-dead-code-audit.md` and `P7-platform.md`, and items accepted by ADR-0001. Section 2 lists the exclusions; section 4 lists accepted residuals.
- **Finding key:** `LAZY` = the port simplified or dropped a UI that GPUI/gpui-kit can reproduce; `PRIM` = GPUI/gpui-kit genuinely lacks the primitive; `DELIB` = accepted ADR/plan decision; `UNCLEAR` = needs an owner decision or a second look.
- **Severity:** HIGH = obvious visible regression or missing product affordance; MED = noticeable on the surface; LOW = polish or edge state.

> **Reading rule:** "Iced ref" is the original behaviour; "GPUI ref" is the current port. Paths are relative to the repo root. Where an item names a kit source, the path is under the Cargo registry checkout used by the audit (`gpui-component-0.13.0` / `gpui-pre-0.3.16`).

---

## 1. Executive summary

The port is structurally faithful. Palette derivation, viewer scroll/anchor maths, compare split, page order, hit geometry, translation language/profile option rules, and most control wiring match the original. The divergence is not random: it clusters into six root causes.

| Root cause | What it produces | Representative findings |
| --- | --- | --- |
| **Missing feedback layers** | Opening, exporting and translating have no blocking/progress UI; manual mode has no banner | SH-01, SH-02, RES-02, VW-01 |
| **Wrong semantic theme role** | Viewer chrome and marquees use `theme.accent`, which this theme defines as an 8% hover wash; brand accent is `theme.primary` | VW-03 |
| **Fixed `px()` where Iced used `scale::s()`** | `ui_font_size` zooms rem-based parts but not panel/Home text; row heights grow around static text | TH-01 |
| **Iced primitives replaced by bare kit components** | Card, pill/segmented, chip/tab, scrollbar and badge languages disappear | ST-07, TH-04, TH-05, SH-04 |
| **Controls dropped during widget replacement** | Repaint, Reset, Auto Detect, Series editing, picker footer/sets, export cancel | HM-01, NP-01, NP-03, SP-02..04, VW-01 |
| **Modal geometry not ported** | Settings 80% → 860×600; New Project 640×520 → 448 default; dialogs auto-size | SH-06, NP-02, ST-03 |

### 1.1 New findings by surface

| Surface | HIGH | MED | LOW | Most visible issue |
| --- | ---: | ---: | ---: | --- |
| Shell / chrome | 2 | 6 | 2 | Opening splash and export overlay missing |
| Home | 1 | 2 | 2 | Series cell no longer editable |
| New Project | 3 | 3 | 1 | No destination field; 448px default clips the form |
| Onboarding | 1 | 5 | 1 | Models/preferences step order swapped |
| Settings frame + tabs | 4 | 13 | 4 | Search is a navigation index; cards/icons/headers gone |
| Editor layout / panels | 0 | 4 | 2 | Rail/actions moved inside the Viewer panel |
| Results / translation | 2 | 4 | 2 | Base/target rows and busy state missing |
| Styling panel / picker | 3 | 7 | 2 | Inline editing, SV square, library sets lost |
| Layers panel | 2 | 5 | 2 | Patch thumbnails and canvas selection feedback lost |
| Viewer | 4 | 11 | 3 | Manual banner, page insets, accent-role chrome |
| Dialogs / feedback | 0 | 7 | 3 | Left-aligned footers, lost danger styling |
| Theme / typography | 2 | 3 | 1 | Zoom coverage and dark-only tab text |
| **Total** | **24** | **70** | **25** | |

Counts exclude the items already tracked in section 2 and the accepted residuals in section 4.

---

## 2. Already tracked elsewhere (not re-filed)

These are real visual/UX gaps, but they already have an owner or a written disposition. They are listed once so this report is not read as discovering them twice.

| Item | Tracked in | Visual/UX impact | What this report adds |
| --- | --- | --- | --- |
| Style Auto Detect has no trigger | `P8-dead-code-audit.md` → Unwired | Styling button looks enabled but does nothing | None; SP section cross-references only |
| Inpaint Repaint has no trigger | P8 → Unwired | Layers row shows Delete only | None; LY section cross-references only |
| Layers row cannot deselect | P8 → Unwired | Clicking the selected patch again keeps it selected | LY-02 covers the missing canvas bbox/toolbar, not deselect |
| Results selection does not scroll into view | P8 → Unwired | Viewer selection highlights a row that may be off-screen | None |
| `ControlKind::Checkbox` never constructed | P8 → Unwired | Independent booleans render as `Switch` where Iced used checkboxes | ST-14 records the affected rows but does not re-file the control gap |
| Per-region cursors / Crosshair parity | P8 → Unwired | No crosshair over pages in manual mode | VW-09 covers the broader hit/paint gating it belongs to |
| Export total-failure dialog missing | P8 → Other parity candidates #2 | A failed export only writes a status line | SH-02 covers the missing overlay, progress and Cancel |
| Escape does not cancel drags | P8 → Unwired | No keyboard escape from a drag gesture | None |
| Onboarding stepper labels duplicated | P8 → Unwired | Same labels, no visible difference | None |
| Styling working copy not committed before save/close | P8 → Other parity candidates #1 | Edits can be lost on save | Not visual; out of scope |
| Light/dark + DPI legibility pass | P7 #248 | Real-window contrast unproven | TH-02 identifies a concrete dark-only token causing part of it |
| Icon-only accessible names, missing roles | P7 #246 / #247 | Screen-reader discovery, not pixels | ST-01 notes that search-result rows are also mouse-only |
| Focus-ring visibility | P7 #248 | Ring legibility unproven | None |
| Window persistence, reduced motion, update plumbing | P7 sections 1–3 | No visual finding | None |
| Manual OCR selection unavailable | `P6-engine-runs.md` | Manual Start reports unavailable in OCR mode | None |

When a surface below says "P8 known", it means the item is excluded from the counts and needs no new ticket.

---

## 3. Findings

### 3.1 Shell / chrome

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| SH-01 | HIGH | LAZY | **Project-open splash is gone.** Iced blocks input with a 520×280 card, 45% dim + blur, 22px "Opening project…", and cycling 11px status lines (unpacking, parsing, failed→yellow). GPUI opens the tab and renders the normal empty editor, so a slow load looks like an empty project. | `src/app/view.rs:57-62,138-160,162-215`; `ui/src/shell/mod.rs:207-243` → `shell/mod.rs:1265-1293` (`spawn_load`), `shell/mod.rs:2540-2646` (render), `features/project/editor_view.rs:708-711` |
| SH-02 | HIGH | LAZY | **Export progress overlay and Cancel are gone.** Iced shows a 520×280 card with "Exporting images…", a bar + percent, "Exporting {done} of {total}… (N failed)", the folder path and a Cancel button. GPUI only writes status text; `ExportRun::cancel` has no UI caller. The separate total-failure dialog is already P8-tracked. | `src/app/view.rs:65-75,273-370` (Cancel `:351`) → `features/project/runs/export.rs:1077-1100`, `editor_view.rs:1848-1895`; no `ExportCancel` command |
| SH-03 | MED | LAZY | **Document-tab overflow entries render as "Unnamed".** Iced draws the label inside each chip. GPUI tabs pass only `.aria_label(title)` + a child `div().truncate()`; the kit overflow menu reads `Tab.label`, which is unset. | `ui/src/chrome/tabs.rs:261-272` → `shell/tab_bar.rs:365-373`; kit `tab_bar.rs:756-764` |
| SH-04 | MED | LAZY | **Tab chips became opaque folder tabs.** Iced: 160×24 translucent chips, top radius 6, 12px, transparent inactive, 0.70 active. GPUI: `.folder().small()` with an opaque bar, separators, selected-tab curve into content, 14px text, no chip translucency over the aurora. | `ui/src/chrome/tabs.rs:20-76,227-234` → `shell/tab_bar.rs:294-300`; kit `tab.rs:986-1055` |
| SH-05 | MED | LAZY | **Aurora is cut off behind the title/tab strip.** Iced uses a transparent palette and stacks the aurora under a 32px title bar. GPUI maps `title_bar`/`tab_bar` to an opaque `base_h` and the kit paints its own opaque gradient + 1px bottom border; the top 34px is flat. | `src/app.rs:403-406`; `NeverLiieIcedWidgets/src/title_bar/style.rs:21-25` → `shell/theme.rs:603-604`; `shell/title_bar.rs:125` |
| SH-06 | MED | LAZY | **Settings modal sizing policy changed.** Iced: 80% of the window in both axes, sidebar 170 scaled. GPUI: fixed 860×600, sidebar 208 fixed, so on a 1024×600 window the dialog is nearly full-screen and ignores zoom. | `ui/src/settings.rs:3614,3678` → `settings_ui/view.rs:107-111,463-465,724` |
| SH-07 | MED | LAZY | **First-run window size is not the legacy size.** Iced starts at 1024×600. GPUI passes only `TitleBar::window_options()` (+ restored bounds), falling back to GPUI's 1536×1095. | `src/main.rs:284-286` → `bootstrap.rs:66-67` |
| SH-08 | MED | DELIB + residual | **Scrim depth/coverage changed.** Iced dims per overlay (40/45/55/70%) and keeps the title bar interactive; the Root scrim is the kit default 20% black and covers the title bar/tabs. The blur drop is ADR D1; the depth/title-bar interaction is recorded as an accepted deviation in section 4. | `src/app/view.rs:94-99`; `ui/src/settings.rs:3753` → `shell/theme.rs:602-604`; kit `default-theme.json:302` |
| SH-09 | LOW | LAZY | **Onboarding shows full app chrome.** Iced hid the tab strip while setup was mandatory; GPUI keeps the Home chip, `+`, gear and document tabs visible. | `src/app/view.rs:16-20` → `shell/mod.rs:2443-2446,2639-2643` |
| SH-10 | LOW | LAZY | **Home chip uses a document icon** instead of the app icon. | `ui/src/chrome/tabs.rs:174-181` → `shell/tab_bar.rs:323-333` |

### 3.2 Home

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| HM-01 | HIGH | LAZY | **The Series table cell is read-only.** Iced's cell is a searchable dropdown with "No series", all names and a "+ New series" footer; choosing one opens an inline series editor under the row. GPUI renders truncated text and the row menu has only Open / Remove / Reveal / Copy, so a project cannot be reassigned or a series created from Home. Plan §8.4 expected the inline field. | `ui/src/home.rs:235-320,544-545` → `features/home/rows.rs:209-219`; `interactions.rs:142-150` |
| HM-02 | MED | LAZY | **Footer CTA stack is permanently in the hover state.** New/Open and the gear use `bg(panel_hover())` at rest, whereas Iced's rest fill is the card PANEL_BG (it only brightens on hover). | `ui/src/home.rs:461-491`; `ui/src/panel/mod.rs:32-35` → `sidebar.rs:216,301` |
| HM-03 | MED | LAZY | **Long series names wrap instead of ellipsizing.** The sidebar item is a plain label with no truncate/no-wrap, so row heights change inside the fixed 176px card. Iced uses `EllipsisText::max_lines(1)`. | `ui/src/home.rs:81` → `sidebar.rs:158` |
| HM-04 | LOW | LAZY | **Row/nav rhythm drift.** Nav padding 10 vs 10/8, group header 8 vs 8/6, no pressed state, name column 13px vs 12px, header bar 12px vs 10px vertical, and the 10px shell gutter is absent (cards 10px closer to the window edge). | `ui/src/home.rs:125,340,438,624`; `ui/src/shell/mod.rs:22` → `sidebar.rs:58-59,181-182`; `rows.rs:52,188,289-290`; `home_view.rs:1247` |
| HM-05 | LOW | LAZY | **Home list/sidebar have no visible scrollbar** (bare `overflow_y_scroll`); Iced uses its styled scrollbar. | `ui/src/home.rs:455,552`; `ui/src/scroll.rs:13-25` → `home_view.rs:1149-1156`; `sidebar.rs:242` |

### 3.3 New Project

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| NP-01 | HIGH | LAZY | **Destination / "Save to" field and Change link are missing.** Create is always enabled; the file is written beside the source. Iced shows the chosen location, a Change link, gates Create until a location exists, and auto-fills the project name from it. | `ui/src/new_project.rs:397-412,546-550`; `ui/src/new_project.rs:227`; `src/app/new_project.rs:659-670` → `new_project/create.rs:11-16` ("no project-location field exists"), `dialog.rs:539-592` |
| NP-02 | HIGH | LAZY | **Dialog never sets its size.** Iced is a fixed 640×520, radius 10, centered card. GPUI sets no `.w()/.h()/.centered()`, so the kit default 448px / top-anchored dialog is used; the 8-thumb strip (8×48 + 7×8 = 440px) exceeds the ~390px content width and the four intake buttons cramp. | `ui/src/new_project.rs:19-20,624-626` → `new_project/dialog.rs:322-335`; kit `dialog.rs:223-224,719` |
| NP-03 | HIGH | LAZY | **Empty-state drop zone lost.** Iced draws a dashed 1.5px outline (accent on hover), 36px padding, a 15px "Drop a folder or images here", a 12px format/sort hint, centered folder/images buttons and an 11px "…or input path below". GPUI shows the full form immediately; the "drop zone" is a plain 1px border around it, with no prompt, dashed outline or emphasis target. | `ui/src/new_project.rs:96-157,231-301` → `dialog.rs:508-525` |
| NP-04 | MED | LAZY | **Source summary card missing.** No folder·count line, no "N pages · size · full path", no Change link; only the bare thumbnail strip. | `ui/src/new_project.rs:302-388` → `dialog.rs:585` |
| NP-05 | MED | LAZY | **Language pills became a free-text input.** Iced: three 12px pills, 7/14 padding, radius 20, tinted accent + accent border when active. GPUI: an ordinary input pre-filled "Korean" with a validation error for other values. | `ui/src/new_project.rs:22,187-217,390-395` → `inputs.rs:71-74,266-272`; `dialog.rs:586-591` |
| NP-06 | MED | LAZY | **Series section is always expanded** and "+ New series" moved out of the dropdown footer. Iced starts collapsed as "+ Add to a series"; expanding shows a searchable dropdown whose footer creates a series. | `ui/src/new_project.rs` (series section) → `dialog.rs:539-592`; `series.rs` |
| NP-07 | LOW | LAZY | **Thumbnail strip loses its fixed cell geometry** when the 448px dialog squeezes it: cells shrink below 48×64 and the +N overflow can be pushed out. | `ui/src/new_project.rs:25-26,318-368` → `thumbnails.rs:132-159` |

### 3.4 Onboarding

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| ON-01 | HIGH | UNCLEAR | **Step order swapped: Models and Preferences.** Iced is welcome → models → preferences → translation → done; GPUI is welcome → preferences → models, so the stepper shows Models as "3/5". Both port comments claim legacy parity, but the Iced source and its welcome bullet order put downloads first. No ADR/plan support was found. | `ui/src/onboarding.rs:1119-1124`; `src/app/onboarding.rs:191-200` → `features/onboarding/state.rs:44-50`; `mod.rs:689-693` |
| ON-02 | MED | LAZY | **Wizard is no longer chrome-blocking.** Full title bar/tabs/settings remain visible; Iced hid the tab strip while setup was mandatory. | `src/app/view.rs:16-20` → `shell/mod.rs:2443-2446,2639-2643` |
| ON-03 | MED | LAZY | **Card surface/size diverges.** 560×520 PANEL_BG card, radius 12, no border → 600×560 `theme.background` with a 1px border and kit radius 6, so the panel blends into the aurora; only the outline separates it. | `ui/src/onboarding.rs:1209-1221` → `onboarding/mod.rs:73-75,663-669` |
| ON-04 | MED | LAZY | **All inner cards/dividers dropped.** Welcome benefits, each model row, Appearance/Automation, the three translation sections, Tip and Next steps lose their 6% fill + 8% border + radius 8 + padding, and section headings lose their rules. | `ui/src/onboarding.rs:22-33,44-54,566-571,686-691,800-801,856-861,985-990,1038-1044,1068-1073,1082-1086,1109-1113` → `steps.rs:146-181,314-483,593-810` |
| ON-05 | MED | LAZY | **Icons/illustrations dropped.** 28px Sparkles, 14px Download/Palette/Languages bullets, Palette/Sparkles card titles, PlugZap/Star/Globe/Info section icons and footer icons become "•" text bullets/plain headings. Lucide assets are registered. | `ui/src/onboarding.rs:549,557-565,734,784,830,962,1010,1046,1082,1101` → `steps.rs:163-172,204,260,641,750,772`; `bootstrap.rs:20-25` |
| ON-06 | MED | LAZY | **Connected-provider row loses controls/state.** No 6px status dot, no Disconnect, no Close on an expanded row, no "Recommended" chip. Only Reconnect/Connect remains; clicking an expanded row re-seeds instead of closing. | `ui/src/onboarding.rs:252-292,437-451` → `steps.rs:551`; compare the already-ported Settings row, `settings_ui/tabs/translation.rs:535-600` |
| ON-07 | LOW | LAZY | **Failed download row loses the red bar tint.** Only the label turns danger; the progress bar keeps its normal tone. | `ui/src/onboarding.rs:647-670` → `steps.rs:365,427-435` |

### 3.5 Settings frame and navigation

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| ST-01 | HIGH | LAZY | **Search results are a flat navigation index, not filtered settings.** Iced concatenates the real per-tab card builders, so matches render as live controls with headers/help. GPUI prints "Search results for 'q'" + one label/tab row per descriptor; clicking switches tabs and clears the query. Rows are plain clickable divs with no focus handle/tab stop, so they are mouse-only and do not reveal the matched field. | `ui/src/settings.rs:3522-3608` → `settings_ui/view.rs:600-663`; `open_search_result` `:547-557` |
| ST-02 | HIGH | LAZY | **Search coverage is incomplete.** Project contributes zero descriptors, so "project/series/group/sidebar" returns no matches; Translation contributes only two, so provider names, recommended descriptions, Docs and Manage Models are not searchable. Iced filters the Project and Translation cards by those terms. | `ui/src/settings.rs:1306,2613-2696,3549` → `tabs/mod.rs:46-50,314-317`; `tabs/translation.rs:161-180`; `registry.rs:301-306` |
| ST-03 | MED | LAZY | **Dialog geometry and sidebar scaling changed** (see SH-06): fixed 860×600 + 208px sidebar instead of 80% / 170 scaled. On small windows the body has less usable room and long tabs scroll invisibly. | `ui/src/settings.rs:3614,3678,3710-3745` → `view.rs:107-111,463-465,724` |
| ST-04 | MED | LAZY | **Tab buttons lost their visual language:** 3×18 accent bar, 14px Lucide icon, accent icon on selection, muted→white label swap, 9% selected / 6% hover fills. GPUI is a ghost/selected kit Button with a text label only. | `ui/src/settings.rs:129-190` → `view.rs:511-530` |
| ST-05 | MED | LAZY | **Settings body has no visible scrollbar.** Every Iced tab is wrapped in a styled scrollable; GPUI uses bare `overflow_y_scroll()` while Results/Layers/Styling add `Scrollbar::vertical`, so long tabs scroll with no affordance. | `ui/src/settings.rs:3588-3592`; per-tab scrollables `1115,1428` → `view.rs:590-598`; precedent `panels/styling/mod.rs:1184-1188` |
| ST-06 | LOW | LAZY | **Sidebar rhythm/search chrome flattened.** Iced: black-50% full-height panel, left-rounded 8px, 10px gaps, 1px rule under search, 12px search icon, 12px/6×8 field metrics, SearchX empty state with query echo/examples. GPUI: bare column + `border_r_1`, `gap_1`, no divider or search icon, one muted empty line. | `ui/src/settings.rs:1096,3627-3650,3674-3693` → `view.rs:614,717-731` |
| ST-07 | MED | LAZY | **The settings card primitive is gone across every tab.** Iced cards use `CARD_BG` 6% white, 1px 8% border, radius 8, padding 10, 7px inner spacing, an accent 14px icon, 13px title + 11px muted subtitle and `item_separator` rules. GPUI mostly renders bare `gap_*` columns; even the partial General card is border-only with no fill/radius/icon. Affected: Advanced, OCR, Inpaint, Styling, Translation, Project, Manage Models. This single loss flattens hierarchy identically across the surface. | `ui/src/settings.rs:41-42,94-104,105-129` → `tabs/advanced.rs:1108-1219`; `tabs/ocr.rs:787-803`; `tabs/inpaint.rs:636-718`; `tabs/translation.rs:751-861`; `tabs/project.rs:550-649`; `manage_models.rs:588-779`; `tabs/general.rs:647-661` |
| ST-08 | MED | LAZY | **Form-row alignment and type hierarchy changed.** Iced fixes a 160px label column, 12px label and 11px helper. GPUI stacks labels above full-width controls (or right-aligns a 176px control), uses default-size labels and `text_sm` helpers; the aligned label/control spine is lost and cards grow taller. | `ui/src/settings.rs:408-421` → `tabs/ocr.rs:766-780`; `tabs/advanced.rs:1252-1290`; `tabs/project.rs:585` |
| ST-09 | LOW | DELIB + residual | **Three GPUI-only Advanced cards (Paths, File association, Diagnostics) and a page heading push the only legacy Advanced control (Translation transfer) below the initial viewport.** The additions are documented; the ordering is the residual. | `ui/src/settings.rs:1633-1662` → `tabs/advanced.rs:64-66,1102-1203,1215-1227` |
| ST-10 | LOW | DELIB + residual | **Nested dialog sizes:** Manage Models is back to the legacy 540×500 card and Connect to the legacy 360px width; Connect keeps a 340px height because the kit dialog's 84px chrome plus the three-field custom form's 32px inputs need it (Iced's 250px only fit its ~22px inputs). The residual height is recorded in section 4. | `ui/src/connect.rs:19-20,165-166`; `ui/src/manage_models.rs:24-25,316-317` → `connect.rs:72-87,531-532`; `manage_models.rs:77-87,542-543` |

### 3.6 Settings tabs

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| ST-11 | HIGH | LAZY | **Aurora hue wheel removed.** Appearance keeps a hex text input and helper text; the 180×180 draggable wheel with live palette is gone, so users cannot pick a hue visually. | `ui/src/settings.rs:650-652`; `ui/src/background.rs:538-560` → `tabs/general.rs:927-939` |
| ST-12 | MED | LAZY | **Updates live-state block stripped.** No "vX → vY", no scrollable release-notes box (72px / 800-char cap), no progress bar; only a one-line status. "Download" opens the popup instead of downloading; Dismiss/Later is gone. | `ui/src/settings.rs:3348-3445` → `tabs/advanced.rs:1489-1494`; `platform/updater.rs:292-295` |
| ST-13 | MED | LAZY | **"Setup Wizard / Start setup again…" card absent**, while the onboarding Done step still tells users it exists in Settings → General. | `ui/src/settings.rs:1019-1035` → `tabs/general.rs:38-39`; dangling copy `onboarding/steps.rs:796` |
| ST-14 | MED | LAZY (P8-known control gap) | **Control-language drift:** theme mode is a radio pair instead of an equal-width segmented pill; UI font size is a slider instead of a typed/stepped NumberInput (8–30, Shift=5); independent booleans use switches where Iced used checkboxes. The checkbox gap is P8-tracked; the radio/slider changes are new. | `ui/src/settings.rs:478-491,615-628,958-1063` → `tabs/general.rs:635-640,859-881`; `tabs/advanced.rs:1472-1477` |
| ST-15 | MED | LAZY | **Advanced card content/behaviour drift:** export descriptions ignore the Export-profile picker and always describe the project-selected profile; Enter-to-import was dropped; no-project subtitle variant lost; description/copy use `text_sm` so helper hierarchy is flattened. P8 already notes the control gap; this row covers the visible state. | `ui/src/settings.rs:1467-1494,1586-1615` → `tabs/advanced.rs:679-685,1232-1294` |
| ST-16 | MED | LAZY | **OCR tab: card/header gone, no "Not available in this build" state, separators removed.** GPUI renders the OCR tab unconditionally even though the GPUI crate has per-subsystem features and `test-ui` drops OCR. Label/control alignment also becomes a wide right-aligned 176px control. | `ui/src/settings.rs:1718-1771,1849-1866` → `tabs/ocr.rs:103,766-804,108-112` |
| ST-17 | MED | LAZY | **Inpaint tab: warnings changed from amber inline text to red stacked lines; card/header/icons/separator gone; "Mixed" can stay selectable/stale after auto-style detection changes** because the model list only updates when the selection changes. | `ui/src/settings.rs:2127-2329` → `tabs/inpaint.rs:168-176,583-590,636-718` |
| ST-18 | HIGH | LAZY | **GPUI-only Styling settings page is much shallower than the only Iced styling surface.** Bare hex inputs (no swatch/picker), no gradient default editor (a gradient preset shows its unused solid colour), bundled fonts only (no system/Featured/All), no per-family previews, Bold/Italic always enabled, align/case/presets are plain dropdowns. The page itself is additive; the missing power is the divergence. | `ui/src/panel/styling.rs:239-433,903-946` → `tabs/styling.rs:1683,1756-1828`; `panels/styling/font.rs:94-101` |
| ST-19 | MED | LAZY | **Translation tab: section icons, Recommended chip and Manage Models row/helper lost.** Provider-specific base-URL placeholders collapse to one 11434 example; dialogs grow (ST-10). | `ui/src/settings.rs:2709-2927`; `ui/src/connect.rs:70-89` → `tabs/translation.rs:504-517,658-665,819-861`; `connect.rs:238-240,636-642` |
| ST-20 | MED | LAZY | **Project tab: series create moved out of the dropdown footer; grouping ("Series" divider/label) lost; no-project copy changed; field alignment changed; Home-side refresh affordance/hint dropped.** | `ui/src/settings.rs:1310-1398,408-416` → `tabs/project.rs:550-665` |
| ST-21 | LOW | LAZY | **Manage Models loses per-provider cards/separators:** flat 40/36px rows with no grouping chrome. | `ui/src/manage_models.rs:28-37,199-253` → `manage_models.rs:588-779` |

### 3.7 Editor layout and panel chrome

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| ED-01 | MED | LAZY | **Tool rail + Start-OCR/status row moved inside the Viewer dock panel.** Iced has the rail as a full-height sibling and the actions row spanning viewer+styling. Consequences: the rail starts ~36px lower and is shorter; the 55% viewer slot now includes rail+gap so the page card shrinks ~18px while styling grows; the status line truncates; styling's top ~42px is blank; when the Viewer tab is inactive the rail/actions disappear. | `ui/src/shell/mod.rs:149-164`; `ui/src/toolbar.rs:150-155` → `editor_view.rs:963-1048,1018-1025` |
| ED-02 | MED | LAZY | **Results card pushed down 42px** by `pt(42)`, leaving a blank strip above it and making the left column asymmetric (Layers uses only `p(6)`). The constant's comment claims this matches Iced, but Iced's left column starts at the 10px outer padding. | `ui/src/shell/mod.rs:65-105` → `panels/results/mod.rs:1358-1363`; `panels/mod.rs:24-28`; `layers/mod.rs:648` |
| ED-03 | MED | LAZY (dock residual) | **Aurora no longer shows through the 12px gutters.** Iced's GAP/OUTER_PADDING are transparent over the aurora. GPUI disables the kit divider to expose "aurora-filled gutters", but every dock tab-panel frame paints `theme.background`, which maps to the opaque aurora base; only the 4px root padding is transparent. | `ui/src/layout.rs:25-31`; `ui/src/shell/mod.rs:174-178` → `editor_view.rs:3111,1727-1735`; kit `tab_panel.rs:773-776`; `shell/theme.rs:598` |
| ED-04 | MED | LAZY | **Results rows use guessed fixed heights and no inter-row gap.** Height is `rem*(4.5+lines*1.25)` from a 26-characters-per-line estimate; rows are fixed and touch, so long text clips into the next row and the editing row cannot grow. Iced auto-sizes rows and spaces the list by 8px. | `ui/src/panel/results.rs:752` → `panels/results/row.rs:53,88-104,223`; `results/mod.rs:1252-1266` |
| ED-05 | LOW | LAZY | **Panel action/rail metrics drift:** OCR progress moved out of the Stop button (bar no longer inside the click surface, percent auto-width so 99→100 jitters); rail buttons 28×28 ghost / 4px gaps vs 36×36 filled / 6px. | `ui/src/panel/actions.rs:27-56,92-101`; `ui/src/toolbar.rs:14,24,145-152` → `panels/actions.rs:226-292`; `features/project/toolbar.rs:274-291,396-410` |
| ED-06 | LOW | LAZY | **Empty-state copy loses its call to action:** "No pages yet." vs "No images loaded. Click \"Open Images\" to pick some."; results collapse every empty case to "No entries yet." | `ui/src/main_area/view.rs:12-18`; `ui/src/panel/results.rs:723-733` → `editor_view.rs:706-712`; `panels/results/mod.rs:131,1244-1249` |

### 3.8 Results panel and translation/profile UX

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| RES-01 | HIGH | LAZY | **Translate mode lost the base/target two-column rows.** Iced renders two labelled BOX_BG boxes per row (base/target profile names), so the translation is visible. GPUI always renders one profile label + one text box built from the selected profile; the Base/Target pickers have no effect on the list. | `ui/src/panel/results.rs:295-312` → `results/row.rs:109-119,221-262`; `results/mod.rs:578-591,1310-1318` |
| RES-02 | HIGH | LAZY | **No translating/busy state.** Iced appends an animated 4px gradient LoadingBar and disables Translate/Retranslate while `is_bulk_busy()`. GPUI has no loading element and `can_translate = !rows.is_empty() && payload.is_some()`; a click during a run only yields "Wait for current task to finish." `bulk_busy` already exists in the editor but is never passed to the panel. | `ui/src/panel/results.rs:158-164,629,779-781`; `src/app/state.rs:459-468` → `results/mod.rs:1108,1266,1339-1348`; `translate_bar.rs:173`; `editor_view.rs:2909-2917` |
| RES-03 | MED | LAZY | **"Not connected" bar is a dead end.** Iced has a gear with "Open translation settings" that jumps to Settings→Translation. GPUI returns the sentence only. | `ui/src/panel/results.rs:676-700` → `translate_bar.rs:132-140,17-20` |
| RES-04 | MED | LAZY | **Model dropdown lost the "Manage models…" footer.** Kit Combobox has a footer slot, so this is reproducible. | `ui/src/panel/results.rs:610-620` → `translate_bar.rs:142-150`; kit `combobox.rs:902` |
| RES-05 | MED | LAZY | **Translate bar chrome/layout changed:** always two stacked rows (Iced goes one row above 360px); dark inset BOX_BG/radius-4 strip → transparent 1px-outline box with larger padding/type; Send icon → primary "Translate" text button. | `ui/src/panel/results.rs:577,622-636,638-670,701-709` → `translate_bar.rs:123-181` |
| RES-06 | MED | LAZY | **Picker semantics/status feedback changed.** Choosing the current target as base is silently accepted and the target rewritten; Iced refuses with "Base and target must differ." and writes a status line for every pick/mode switch. GPUI applies the change with no status. | `src/app/translation.rs:559-566,592-598,625,642-645,702`; `src/app/profile.rs:21` → `results/mod.rs:689-723,748-774,809-814` |
| RES-07 | LOW | LAZY | **Single-click-to-edit became double-click-anywhere.** | `ui/src/panel/results.rs:180-194`; `src/app/edit.rs:145-153` → `results/mod.rs:975-991` |
| RES-08 | LOW | LAZY | **Row spacing/labels/highlight drift:** no 8px list gap, label→box gap 4 vs 2, selected profile label brightens instead of staying MUTED, text selection highlight is opaque slate instead of 30% accent. | `ui/src/panel/results.rs:57,112,186,198,201,300,307,752` → `results/row.rs:184-193,229-259`; `shell/theme.rs:611` |

### 3.9 Styling panel and color picker

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| SP-01 | HIGH | LAZY | **The closed color field is no longer inline-editable.** Iced's pill contains editable hex, alpha % and gradient angle with wheel/arrow stepping and hover/focus borders. GPUI is one Button with static `#RRGGBBAA` / `start -> end` text and non-editable suffix; every edit requires opening the popover. | `ui/src/panel/styling.rs:77-114`; `NeverLiieIcedWidgets/src/hex_color_input/mod.rs:3-9,46-64,751-807` → `color_field.rs:1162-1188` |
| SP-02 | HIGH | LAZY | **Picker lost the SV square and colored tracks.** Iced has a 149px saturation/value square + hue strip; GPUI has four flat H/S/B/A sliders whose tracks are a single theme colour. ADR requires the full custom picker. | `NeverLiieIcedWidgets/src/color_picker/overlay.rs:2339-2366,7365-7429` → `color_field.rs:15-20,699,829-851` |
| SP-03 | HIGH | LAZY | **Library set management removed.** No "+" named-set creation, no close/remove set; `ColorLibrary` has no add/remove-set API. ADR names library support explicitly. | `color_picker/overlay.rs:2057-2193,2628-2660,6046-6135` → `color_field.rs:965-1010`; `color_library.rs:153-190` |
| SP-04 | MED | LAZY | **Picker footer gone:** no Original/New comparison, Reset, OK/Cancel; dismissal is outside-click only and edits apply immediately, so there is no way to abandon a pick. | `color_picker/overlay.rs:2326-2328,2801-2825,6596-6664`; `ui/src/panel/styling.rs:73-91` → `color_field.rs:28-35,1050-1097` |
| SP-05 | MED | LAZY | **RGB/HSV channel tabs and editable channel values gone:** four fixed rows with non-editable readouts, raw alpha 0–255 instead of percent everywhere. | `color_picker/overlay.rs:2409,2469-2523`; `hex_color_input/mod.rs:150-160` → `color_field.rs:465,831-851` |
| SP-06 | MED | LAZY | **Gradient editor simplified:** fixed 28-band preview that ignores angle, Start/End buttons and one angle NumberInput; no draggable stop pins, no Rect/HSV/RGBA editor tabs. | `color_picker/overlay.rs:10-12,2374-2396,2429-2523` → `color_field.rs:905-959` |
| SP-07 | MED | LAZY | **Transparency checkerboards gone** from library/recents swatches, Original/New previews and preset tiles, so semi-transparent colours read against the wrong backdrop. | `color_picker/overlay.rs:6204-6229,6637-6645`; `ui/src/panel/styling.rs:802-806` → `color_field.rs:380-401,1130-1146`; `presets.rs:100-123` |
| SP-08 | MED | LAZY | **Eyedropper lost its magnifier lens and pipette icon.** Only a 20px sample swatch + hex text remains; Iced tracks a 13×13 zoom lens with grid/crosshair/hex pill. | `color_picker/overlay.rs:123-136,275-281,4106-4110` → `color_field.rs:771-824` |
| SP-09 | MED | LAZY / UNCLEAR | **Font picker no longer previews families in their own face; Bold/Italic face-availability states/tooltips gone.** One audit reports the kit Combobox has no per-row font hook; another notes `searchable_list/delegate.rs` supports custom row rendering, so a custom list is a viable path. Needs an implementation decision. | `ui/src/panel/styling.rs:236-340`; `main_area/overlay/style.rs:64-118` → `panels/styling/font.rs:94-111`; `sections.rs:31-37,131-215` |
| SP-10 | MED | LAZY | **Preset tiles/menu lost their look:** no checkerboard, border/hover, bold/italic "Aa" or pressed feedback; the right-click ContextMenu became a persistent inline action row that shifts content and does not dismiss on outside click. Kit PopupMenu exists. | `ui/src/panel/styling.rs:828-947` → `presets.rs:70-150,200-262` |
| SP-11 | LOW | LAZY | **Segmented groups became discrete buttons** (Bold/Italic, align/case); preset strip loses its horizontal scrollbar; hint only appears with no selection; Reset looks enabled but is inert; alpha units inconsistent. | `ui/src/panel/styling.rs:116-170,341-365,487-515,602-760,936-964` → `sections.rs:222-300`; `presets.rs:190-199`; `mod.rs:1086-1093,1158-1164` |
| SP-12 | LOW | LAZY | **Library/Recents are always expanded; picker body is a fixed 300px column with no max-height/inner scroll**, so a full library + recents can clip against the window/dock. | `color_picker/mod.rs:5-12`; `overlay.rs:46` → `color_field.rs:742,965-1083` |

### 3.10 Layers panel

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| LY-01 | HIGH | LAZY | **The actual patch crop is replaced by a generic image icon.** Iced paints the layer pixels with a 3px radius, 20/20/25 background, 18% border and 0.45 opacity when hidden. GPUI paints a flat tile + `IconName::Image`, so every row looks identical and hide only dims the tile. | `ui/src/panel/inpaint.rs:113-163` → `panels/layers/row.rs:243-255` |
| LY-02 | HIGH | LAZY | **Selecting a layer has no canvas consequence:** no patch bbox highlight, no floating Delete/Repaint toolbar, OCR overlays are not hidden, and no status update. Repaint itself is P8-known; this is the missing selection feedback loop. | `ui/src/panel/inpaint.rs:263-272`; `ui/src/main_area/viewer/draw.rs:550-582`; `src/app/inpaint.rs:766-790` → `layers/mod.rs:400-411,472-474`; `editor_view.rs:1419-1435`; no patch paint in `viewer/` |
| LY-03 | MED | LAZY | **Grouping is by consecutive runs of the flat patch list, not by page.** Patches added out of page order produce duplicate headers and non-page order; Iced iterates images in tab order with one header per page. | `ui/src/panel/inpaint.rs:293-347` → `layers/mod.rs:260-320` |
| LY-04 | MED | LAZY | **6px list rhythm lost:** virtual slots are flush (3.5rem row, 1.75rem header), so coloured rows read as one block. | `ui/src/panel/inpaint.rs:387` → `layers/mod.rs:708-722`; `row.rs:60,82` |
| LY-05 | MED | LAZY | **Empty state lost its inset card, footer and third "Tip: click a layer…" line**; primary text is 12px vs 11px. | `ui/src/panel/inpaint.rs:349-379,428-433` → `layers/mod.rs:133-142,660-676` |
| LY-06 | MED | LAZY | **Header eye became a checked Toggle** with a solid accent chip; Iced is a neutral icon button with a Hide/Show tooltip. | `ui/src/panel/inpaint.rs:58-90` → `layers/mod.rs:618-633`; kit `toggle.rs:187-196,242-246` |
| LY-07 | MED | LAZY | **Row type is fixed px while row height/thumb scale with rem**, so at large zoom rows grow into whitespace; iced scales every size. (Covered by TH-01; listed here for the affected row.) | `ui/src/panel/inpaint.rs:109,123-124,239-242` → `row.rs:78-84,245-272` |
| LY-08 | LOW | LAZY | **Titles/subtitles truncate inside a fixed row** where Iced wraps; the unselected-row ellipsis affordance is gone. | `ui/src/panel/inpaint.rs:228-259` → `row.rs:259-276` |
| LY-09 | LOW | LAZY | **Delete is a red danger button instead of a neutral icon chip;** selected title/subtitle brighten to accent-foreground where Iced keeps them fixed. | `ui/src/panel/inpaint.rs:184-243` → `row.rs:184-198,287-296` |

### 3.11 Viewer

#### Composition and chrome

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| VW-01 | HIGH | LAZY | **Manual-mode banner is gone.** Iced replaces the View/Compare pill with a 420px card: title ("Manual Inpaint/OCR Mode"), instructions, "No selections / N selections", `Start Inpaint (N)`/`Start OCR (N)`, Reset, Cancel. GPUI renders an empty 180px slot; Start/Cancel live only in the View menu and Reset has no UI. | `ui/src/main_area/mode.rs:54-149`; `ui/src/main_area/view.rs:30-46` → `viewer/mode_pill.rs:92-102`; `editor_view.rs:797-818`; `shell/menus.rs:122-131` |
| VW-02 | HIGH | LAZY | **Pages are inset and gapped.** Iced stacks tiles flush at x=0 with only a 10px scrollbar gutter. GPUI adds 0.75rem padding/spacing around every page, so pages float in the card, are ~7% narrower, and Compare pairs grow from ~12px to ~26px apart. Confirmed independently by two audits. | `ui/src/main_area/viewer/layout.rs:4-27`; `ui/src/main_area/viewer/mod.rs:529-533` → `viewer/mod.rs:119-153`; `element.rs:332-357,550-557` |
| VW-03 | HIGH | LAZY | **Viewer chrome uses the wrong semantic role.** `theme.accent` is mapped to the 8% white row-hover wash, not the aurora brand colour (`theme.primary`). Selection outline, handle frames, rotate stem/knob, gradient hover, inline-editor border and the inpaint marquee therefore become nearly invisible; OCR/inpaint lose their blue/green coding. | `ui/src/main_area/overlay/mod.rs:53-56`; `ui/src/main_area/viewer/constants.rs:47-48,82-89`; `ui/src/main_area/viewer/draw.rs:491-497` → `viewer/element.rs:882-886,931-967`; `handles.rs:582-583`; `inline_editor.rs:178`; `shell/theme.rs:614,150-152,650` |
| VW-04 | MED | LAZY | **Loading/failed placeholders lost labels and failure colour.** Iced centers 16px "Loading..."/"Failed to load" on opaque tiles, with a dark-red failed tile. GPUI paints a single translucent muted quad (0.12/0.28), no text, so failure reads as a slightly darker blank. | `ui/src/main_area/viewer/draw.rs:33-58`; `ui/src/main_area/viewer/constants.rs:69-76` → `paint_pages.rs:88-108,262-312` |
| VW-05 | MED | LAZY | **Bottom-left quick actions redesigned.** Iced: two 36px circles + 84×32 dark Save chip at 12px inset; Up/Down jump to top/bottom; Save opens a "save/image" menu at its right; buttons hide in manual/Compare-original. GPUI: small ghost buttons at 8px, page-by-viewport paging, menu below, always visible, anchored to the card (over the left raster in Compare). | `ui/src/main_area/viewer/interaction.rs:51-64,84-85`; `ui/src/main_area/viewer/constants.rs:58-62,70-86`; `ui/src/main_area/viewer/mod.rs:1598-1645`; `ui/src/main_area/view.rs:28-45` → `editor_view.rs:899-955`; `viewer/context_menu.rs:201-204` |
| VW-06 | MED | LAZY | **Selection chrome shape/visibility diverges:** 2px rounded accent outline under text vs 1px sharp quad outline over text; white handles + accent border vs accent fill + background centre; handles stay visible mid-drag and during inline editing; the on-canvas Revert button moved to the right-click menu. | `ui/src/main_area/overlay/mod.rs:53-56,184-188`; `ui/src/main_area/viewer/draw.rs:307-331,404,464-506`; `ui/src/main_area/viewer/motion.rs:402-413` → `element.rs:748,924-957`; `handles.rs:152-156,565-583`; `context_menu.rs:106-111` |
| VW-07 | MED | LAZY | **Canvas snap + smart guides removed.** Iced snaps within 6px and draws a pink vertical guide, plus a horizontal guide for Shift axis-lock. GPUI explicitly defers them; Shift constrains silently. | `ui/src/main_area/viewer/align.rs:66-101,134-170`; `ui/src/main_area/viewer/draw.rs:514-560`; `ui/src/main_area/viewer/mod.rs:1773-1781` → `interaction/move_resize.rs:16-19`; no guide paint in `element.rs` |
| VW-08 | MED | LAZY | **Double-click to inline-edit is unreachable.** Entry presses are intercepted by move/resize before the pointer machine, and `MoveResizeOutcome::Click` does not carry `click_count`, so the `>= 2` guard never passes for a real entry. Only the panel row/Rename reaches the editor. | `ui/src/main_area/viewer/mod.rs:1225-1245`; `src/app/edit.rs:140-142` → `element.rs:1229-1278`; `move_resize.rs:512-535,621-630`; `input.rs:470-478`; `editor_view.rs:1266` |
| VW-09 | MED | LAZY | **Manual mode does not gate hit-testing/painting.** Only `HitRegion::Tile` starts a marquee; entry/handle regions still start move/resize, and outline + eight handles + Rename/Delete toolbar stay live. Iced hides handles/toolbar and gives draw priority. (Crosshair cursor is P8-known.) | `ui/src/main_area/viewer/mod.rs:1030-1039`; `ui/src/main_area/viewer/draw.rs:487` → `element.rs:725-729,925-951,1165-1178`; `editor_view.rs:840-878` |
| VW-10 | MED | LAZY | **Inline editor is no longer WYSIWYG.** Iced matches entry font/size (auto or fixed), line-height, letter-spacing, caps, text colour and background, with a 2px accent border and padding to the fitted box. GPUI draws a stock small Textarea on `theme.background` at the raw rect, no padding, 8% border. | `ui/src/main_area/edit.rs:40-107` → `viewer/inline_editor.rs:161-187` |
| VW-11 | LOW | UNCLEAR | **Overlay editor key semantics flipped:** Iced Enter inserts a newline, Esc/Ctrl+Enter commits; GPUI Enter commits and Escape discards, making multi-line overlay entry impossible. | `ui/src/main_area/edit.rs:88-93` → `editor_view.rs:531-533`; `edit_session.rs:109-122` |
| VW-12 | MED | LAZY | **Gradient angle handles are always painted for any gradient-styled entry** and only the first gradient field is enabled. Iced shows a handle only while that field's picker is on the Gradient tab, separately for fill/stroke/background. | `ui/src/main_area/view.rs:109-160` → `handles.rs:20-33,90-107`; `element.rs:758-782` |
| VW-13 | LOW | LAZY | **Entry toolbar became a text bar:** 56×22 dark translucent icon chip (22px Pencil/Trash2) → ~160×32 transparent ghost "Rename"/"Delete"; the legacy 56×22 hit rect still exists invisibly. The "icons render blank" comment is stale because `AllAssets` registers the full Lucide set. | `viewer/constants.rs:31-46`; `viewer/motion.rs:446-484`; `viewer/draw.rs:92-121,194-215` → `viewer/toolbar.rs:44-72,168-216`; `bootstrap.rs:20-25` |

#### Overlay text

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| VW-14 | MED | DELIB | **Glyph sprite transforms are a verified primitive limit.** Rotated/sheared/perspective entries paint upright letters marching along a transformed baseline. Verified against pinned gpui-pre 0.3.16: `Window::paint_glyph` inserts every monochrome/subpixel sprite with `TransformationMatrix::unit()` (`src/window.rs:5601-5673`), `TextSystem::rasterize_glyph` and `Window.next_frame` are `pub(crate)`, and only SVG elements expose a paint transform, so no app-side sprite matrix exists. Glyph placement is still fully mapped: origin, letter-spacing advance, shadow/stroke offsets and gradient samples all pass through the entry affine/perspective. Accepted deviation recorded in section 4. | `ui/src/main_area/overlay/mod.rs:291-306,395-399`; `ui/src/main_area/overlay/warp.rs:333-356` → `viewer/text.rs:19-30,1535-1710`; `gpui-pre window.rs:5601-5673` |
| VW-15 | HIGH | LAZY | **Rounded + gradient background collapses to the gradient midpoint's flat colour**, so a red→blue rounded bubble renders solid purple. The polygon-clip machinery already used for unrounded backgrounds could intersect the rounded outline. | `ui/src/main_area/overlay/mod.rs:163-167`; `ui/src/main_area/overlay/gradient.rs:73-88` → `viewer/text.rs:1455-1469` |
| VW-16 | MED | LAZY | **Gradient text/stroke is flat per glyph** instead of one continuous linear gradient, so large/vertical text bands and emoji are untinted. | `ui/src/main_area/overlay/gradient.rs:176-198` → `viewer/text.rs:1592,1618-1627` |
| VW-17 | MED | PRIM | **Glyph outline strokes are a verified primitive limit: the stroke is an eight-tap halo.** Iced stroked the glyph outline itself (`frame.stroke(&glyph_path, Stroke::default().with_width(stroke_width))`), so thick strokes keep a centred width and joins. Verified against pinned gpui-pre 0.3.16: `Window::paint_glyph` takes a glyph id and one solid colour with no outline accessor (`src/window.rs:5601-5673`), `TextSystem` exposes only `pub(crate)` raster bounds/rasterization (`src/text_system.rs:535-560`), and `ShapedGlyph` carries only id/position/emoji (`src/text_system/line_layout.rs:234-250`), so no app-side glyph outline exists. The port paints eight offset copies at half the stroke width; thick strokes scallop and sharp corners have no joins. Accepted deviation recorded in section 4. | `ui/src/main_area/overlay/text.rs:272-280` → `viewer/text.rs:69-81,1847-1859,1899-1921`; `gpui-pre window.rs:5601-5673`; `text_system.rs:535-560`; `text_system/line_layout.rs:234-250` |
| VW-18 | LOW | LAZY | **Minor overlay fidelity:** rounded backgrounds are 8-segment polygons; background gradients are 24 hard bands; the gradient is sampled over the whole box rather than the text block; empty/whitespace text paints no background box at all. | `overlay/mod.rs:125-215`; `viewer/text.rs:1028-1030,1296-1350,1409-1452` |

### 3.12 Dialogs and feedback

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| DL-01 | MED | LAZY | **Dialog footers are left-aligned.** Iced pushes actions to the trailing edge; the port uses a bare `div().flex().gap_2()` footer. Kit `DialogFooter` already right-aligns with `justify_flex_end`. | `ui/src/dialog/confirm_close.rs:82-97`; `ui/src/dialog/autosave.rs:84-96`; `ui/src/dialog/update.rs:89-98,134-145` → `shell/close_guard.rs:279-297,369-401`; `shell/update_dialog.rs:199-247`; `platform/errors.rs:306-350` |
| DL-02 | MED | LAZY | **Destructive actions lost danger styling.** "Don't Save"/"Discard" are red in Iced; GPUI uses neutral `.outline()` (kit `.danger()` exists and is used elsewhere). | `ui/src/dialog/confirm_close.rs:48-56,87-91`; `ui/src/dialog/autosave.rs:48-56,89-91` → `close_guard.rs:287-291,392-394` |
| DL-03 | MED | LAZY | **Dirty-close copy/listing simplified:** no quoted tab name, no per-tab rows, no "Your changes will be lost…" consequence line; one comma-joined sentence and a generic "Unsaved changes" header; plural "them" for a single tab. | `ui/src/dialog/confirm_close.rs:74-79,101` → `close_guard.rs:219-229,250-251` |
| DL-04 | MED | LAZY | **Autosave prompt dropped the project name and consequence sentence.** GPUI: header "Autosave found" + timestamp only; the tab title is available. | `ui/src/dialog/autosave.rs:73-81,103`; `src/app/state.rs:799-806` → `close_guard.rs:346-358` |
| DL-05 | MED | LAZY | **Update card lost its notes well and fixed shape:** no 72px scrollable 4%-white notes panel/800-char cap, no fixed 480×320, no accent status colours, no Velopack footnote; height now reflows with notes/phase. | `ui/src/dialog/update.rs:22-40,47-49,83-131,149-166` → `shell/update_dialog.rs:157-172,183-186,213-227,292` |
| DL-06 | MED | LAZY | **Update popup precedence reduced.** Iced suppresses the popup over settings, Manage Models, Connect, New Project, loading and export; GPUI only checks close/autosave/onboarding, so it can stack over Settings/New Project. | `src/app/update_popup.rs:66-89` → `shell/update_dialog.rs:60-72` |
| DL-07 | MED | LAZY | **Error dialog lost the error icon.** Iced uses the native error glyph; GPUI is text-only. Kit `AlertDialog` supports an icon. | `src/app/error.rs:63-67` → `platform/errors.rs:358-365` |
| DL-08 | LOW | LAZY | **Dismissal behaviour changed:** close-confirm no longer cancels on backdrop click (Escape still does); the update popup is now backdrop-dismissible where Iced blocked it. | `ui/src/dialog/confirm_close.rs:143-161`; `src/app/update_popup.rs:36-47` → `close_guard.rs:253`; `update_dialog.rs:297` |
| DL-09 | LOW | LAZY | **"Copy details" demoted** to a small ghost icon button vs Iced's normal dialog button; truncation note switched em dash/curly quotes to ASCII and the 900-char cap now includes the new section. | `src/app/error.rs:30,64-68,95-107` → `platform/errors.rs:136-155,315-323` |
| DL-10 | LOW | LAZY | **Update button mapping changed:** neutral buttons → primary Download/Restart + outline Later, order flipped; no control lost. | `ui/src/dialog/update.rs:89-98,134-145`; `ui/src/panel/mod.rs:26-52` → `update_dialog.rs:203-226` |

### 3.13 Theme, typography, shared primitives

| ID | Sev | Class | Finding | Iced → GPUI evidence |
| --- | --- | --- | --- | --- |
| TH-01 | HIGH | LAZY | **`ui_font_size` zoom coverage is split.** Iced scales every size through `scale::s()`; GPUI has no scale module, but only rem-based helpers respond to `theme.font_size`. Editor panels and Home declare literal px (`PANEL_LABEL_SIZE 11 / BODY 12 / SMALL 10`; Home columns 80/150/140; 12px rows), while row heights/padding are rem, so at 18–24pt rows grow around unchanged text. Affected: Results, Layers, Styling, Actions, Home rows/sidebar, viewer entry text sizes that use px. | `ui/src/scale.rs:3-30`; `ui/src/panel/results.rs:87,198,549`; `ui/src/home.rs:53-56,125,511,634` → `panels/mod.rs:32-36`; `results/row.rs:245,254`; `layers/row.rs:231,265,272`; `styling/sections.rs:62,119,368`; `panels/actions.rs:281`; `home/rows.rs:52,188`; `home/sidebar.rs:60`; `shell/theme.rs:691` |
| TH-02 | HIGH | LAZY | **Light-mode inactive tab text is hard-coded for dark mode.** Iced branches (#dcdce1 dark / #28282d light); GPUI defines one constant and applies it in both modes. The strip is near-white in light mode, giving ≈1.1:1 contrast. This is a concrete cause behind P7 #248's light-mode legibility residue. | `ui/src/chrome/tabs.rs:36-42` → `shell/theme.rs:105,646`; kit `tab.rs` reads `tab_foreground` |
| TH-03 | MED | LAZY | **Rem base 12 vs the kit's 16 makes semantic type roles smaller than Iced.** `text_sm`=10.5 and `text_xs`=9 where Iced used 11–13; combined with fixed px in panels, the default UI reads smaller than the original even before zoom. | `ui/src/scale.rs:30-38`; `ui/src/panel/mod.rs` label roles → `shell/theme.rs` base `font_size`; `panels/mod.rs:32-36` |
| TH-04 | MED | LAZY | **The bordered segmented "pill" primitive is gone everywhere.** Iced's `segmented_group` has INPUT_BG fill, 1px border, radius 4, 2px padding/spacing. GPUI uses bare kit TabBar/buttons with no group surface: View/Compare, Edit/Translate, Bold/Italic, styling toggles. | `ui/src/segmented.rs:215-227`; `ui/src/main_area/mode.rs:21-36`; `ui/src/panel/results.rs:400-418`; `ui/src/panel/styling.rs:341-360,426` → `viewer/mode_pill.rs:119-123`; `results/modes.rs:183`; `styling/sections.rs:215-240` |
| TH-05 | MED | LAZY | **Scrollbar affordance is inconsistent:** Home list/sidebar and Settings body have none; Results/Layers/Styling add one. Iced uses its 8px styled scrollbar everywhere. | `ui/src/scroll.rs:13-25` → `home_view.rs:1149-1156`; `sidebar.rs:242`; `settings_ui/view.rs:594-596`; contrast `results/mod.rs:1336`, `layers/mod.rs:754`, `styling/mod.rs:1188` |
| TH-06 | LOW | LAZY | **Selected-row label/tint drift:** results/layer muted labels brighten on selection where Iced keeps them MUTED; text selection highlight is opaque slate instead of 30% accent. | `ui/src/panel/results.rs:186,300`; `ui/src/settings.rs:472` → `results/row.rs:229-237`; `layers/row.rs:220-228`; `shell/theme.rs:611` |

---

## 4. Deliberate / primitive-limited residuals

These are **not** counted as lazy divergence. They are recorded so future parity passes do not re-open them accidentally.

| Item | Basis | Residual visual effect |
| --- | --- | --- |
| Screenshot backdrop blur dropped | ADR-0001 D1 | Modals sit on the flat Root scrim; no frosted/dimmed backdrop image. |
| Kit Root dialog scrim (SH-08) | ADR-0001 P0-02 chose the kit Root; gpui-kit paints the one modal backdrop from the global `overlay` role and exposes only `overlay(bool)`, not a depth (`gpui-component-0.13.0/src/dialog/dialog.rs:375-381,796-806`; `default-theme.json:99,302`) | Every modal uses the same 20% black dark-mode scrim (5% light) instead of Iced's per-overlay 40/45/55/70%, and the scrim covers the title/tab strip. The custom project-open splash and export overlays keep Iced's 45% content scrim and title band. |
| Title bar inert behind a modal (SH-08) | Same kit Root layer: the dialog host occludes the whole viewport (`dialog.rs:770-771`) while Iced's title strip was a visual-only dim over a live title bar (`src/app/view.rs:94-99`) | The title/tab strip is dimmed and no longer hit-tested: tabs and title-bar buttons cannot be clicked while a modal is open (the kit backdrop is a drag area, so the window still moves; a title-band press does not dismiss the dialog). |
| Connect dialog height (ST-10) | Kit Dialog chrome is 16px padding + a 20px title row + two 16px gaps (84px), and kit single-line inputs are 32px tall (`gpui-component-0.13.0/src/dialog/dialog.rs:741-754,838-880`; `gpui-component-0.13.0/src/dialog/title.rs:44`; `gpui-component-0.13.0/src/input/sizing.rs:284`), where Iced's connect modal was a 12px-padded 360×250 card with ~22px inputs (`ui/src/connect.rs:19-20,165-166`) | Connect opens at 360×340 instead of 360×250 (ST-10). At 250 the custom OpenAI/Anthropic form's third field and the Cancel/Connect row would sit behind the dialog body's scrollbar; Manage Models keeps Iced's 540×500 exactly. |
| Custom kit TitleBar | ADR-0001 P0-02/D8 | Kit caption glyphs, 34px bar and stock hover metrics replace the Iced Lucide/32px accent-bordered frame. |
| Dock panes | ADR-0001 D4 | Per-panel dock tab strips exist where Iced had no panel tabs; ED-01/ED-03 are the layout costs layered on top, not Dock itself. |
| Editor chrome around one DockArea (ED-01) | ADR-0001 D4; ED-01 | The rail and Start OCR row are Dock siblings again (full-height rail, actions row above the grid), but a single DockArea spans all four panels, so the rail sits left of the Results column instead of between Results and Viewer, and the actions row also spans the Results column. Splitting them would need two dock areas, losing cross-area drag and one-layout persistence. |
| Native glyph transforms only | ADR-0001 P0-03/D6; verified for VW-14 against pinned gpui-pre 0.3.16: `Window::paint_glyph` (`src/window.rs:5601-5673`) hard-codes `TransformationMatrix::unit()`, `TextSystem::rasterize_glyph` and `Window.next_frame` are `pub(crate)`, and a paint transform is only exposed by SVG elements (`elements/svg.rs:69,80`) | VW-14's origins-only painting is the accepted ceiling: glyph sprites stay upright while their baseline origins, letter-spacing advance, shadow/stroke offsets and gradient samples map through the entry's affine/perspective. A future gpui-pre with a per-glyph matrix would make this a real bug again. |
| True vector glyph stroke (VW-17) | Pinned gpui-pre 0.3.16 exposes no glyph-outline API: `Window::paint_glyph` takes a glyph id and one solid colour (`src/window.rs:5601-5673`), `TextSystem` exposes only `pub(crate)` raster bounds/rasterization (`src/text_system.rs:535-560`), and `ShapedGlyph` carries only id/position/emoji (`src/text_system/line_layout.rs:234-250`). Iced stroked `glyph_path` directly (`ui/src/main_area/overlay/text.rs:272-280`). | VW-17's eight-tap halo is the accepted approximation: one offset glyph copy per cardinal and diagonal direction at half the stroke width reaches a centred outline's outer radius along each tap, but thick strokes scallop and sharp corners have no joins. `stroke_halo_offsets` and `stroke_halo_offsets_ring_the_glyph_at_half_width` pin the ring geometry, and `outline_stroke_halo_rings_glyph_ink` pins the painted stroke ink on all four sides of a glyph's fill. |
| Gradient text fill quantization (VW-16) | A GPUI glyph sprite takes one solid colour (`Window::paint_glyph`, gpui-pre 0.3.16), while Iced filled glyph outlines with one linear-gradient shader (`ui/src/main_area/overlay/gradient.rs:248-326`). The port clips the fill into up to 24 cells along the flow; backgrounds now use GPUI's native linear-gradient shader (VW-18), but a glyph sprite still takes one colour | Large glyphs now sweep the gradient inside their own ink: axis-aligned gradients are 1x24/24x1 cells, diagonals up to 24x24 (masks are the mapped cell AABB, so transformed entries keep the axis-aligned grid). The fill steps in ~1/24 increments instead of Iced's continuous shader; the flat per-glyph fill is gone. |
| Emoji gradient tint (VW-16) | Iced sampled the gradient per bitmap pixel for colour glyphs (`ui/src/main_area/overlay/gradient.rs:330-370`); `Window::paint_emoji` takes no colour and `TextSystem::rasterize_glyph` is `pub(crate)` | Emoji keep their own bitmap colours inside gradient text instead of being tinted by the gradient stops. |
| Native background gradient geometry (VW-18) | GPUI exposes a two-stop linear gradient over a primitive's bounds (`linear_gradient`, quad/path shader), while Iced filled an arbitrary path with endpoints derived from the box projection | The flow direction matches the legacy angle (affine-transformed for mapped entries), but the colour ramp spans GPUI's native gradient line, so diagonal gradients can reach their stops at a different distance than Iced's max-projection endpoints; a warped rounded outline's path bounds are also inset by its corner arcs. |
| Per-family previews inside a kit Combobox | Contested: one audit says no per-row font hook, another notes `searchable_list/delegate.rs` row customization | Treat SP-09 as implementation-choice, not a hard primitive limit. Both the Styling settings font picker and the editor Styling panel's picker use the row hook to preview every family (ST-18, SP-09). |
| System-font Bold/Italic face inventory (ST-18) | GPUI's text system exposes family names but no face list; the settings page and the editor Styling panel scan cosmic-text's bundled database | Bundled families gate Bold/Italic accurately (and use the exclusive switcher where there is no BoldItalic face). System families optimistically report full support, so a single-face system font keeps both switches enabled. |
| Styling settings gradient editor (ST-18) | Kit `ColorPicker` is solid-only; the page composes it with a Gradient switch, two `ColorSelect` stops and an angle field | Solid/gradient mode is an inline switch instead of the Iced picker's Solid\|Gradient tabs, and there is no library/recents/eyedropper inside the settings page (those remain in the editor panel's #128 picker). |
| Gradient stop pins are editor-local (SP-06) | `EntryStyle` stores only the two stop colors; the Iced app rebuilt every value as `Gradient::two` (offsets 0/1) as well | The two pins drag with Iced's 0.02 anti-cross gap and drive the stop bar/preview, but their offsets reset to the ends when a whole gradient is applied or the picker opens. The rendered entry/canvas uses the stop colors only, matching the legacy data model. |
| Kit Popover instead of a draggable picker window | Plan §8.7 chose Popover | No floating-window drag/position persistence; compounds SP-04/SP-12 but is not itself a bug. |
| Gradient pair lifetime on the kit Popover (VW-12) | The Styling picker is a kit `Popover`, and SP-04 keeps its outside press as the cancel path; Iced's floating picker stayed open while its canvas handles were dragged | Fill/Stroke/Background each gate the canvas pair on their own open picker and Gradient tab, and a held gradient drag keeps painting until release. The resting pair disappears when the canvas press dismisses the popover instead of persisting until the picker is closed. |
| Styling header Reset wired (SP-11) | Iced's header reset had no press event (`ui/src/panel/styling.rs:203-213`, `on_press_maybe(None)` renders `Status::Disabled`), so the port wires the same control instead of leaving it inert | Reset loads the settings store's default preset (slot 0, falling back to `EntryStyle::default()`) into the working copy and commits it like a preset apply. |
| Settings store/GPUI entity, settings snapshot plumbing | ADR-0001 D7 | No visual effect by itself. |
| Update service/window persistence/focus semantics | P7 | Covered by P7 #248 manual pass; no new visual gap. |
| UI font-size Shift step (ST-14) | Kit `NumberInput` steps by a fixed value; its step strategy receives no keyboard modifiers | Shift+step still moves one point instead of five. The control is otherwise the legacy typed/stepped NumberInput (8..=30, step 1, typed values clamp). |
| Inline editor letter spacing (VW-10) | GPUI's `TextStyle` has no letter-spacing field and the kit `Textarea` only reads font family/weight/style, size, line height and colour (gpui-pre-0.3.16 `src/style.rs`; gpui-component-0.13.0 `src/input/input.rs`) | The floating editor now matches the entry font, fitted/fixed size, line height, caps fit, text colour, background, 2px accent border and padding, but glyphs keep the font's natural tracking instead of the entry's `letter_spacing`. |

---

## 5. Verified equivalent (no action)

- **Palette/aurora math:** base/accent/hover/active/track/slate derivations and blob falloff match `src/app.rs:422-452`, `ui/src/accent.rs:24-133`, `ui/src/background.rs:206-300`; fixed panel/layer/result palettes match exactly.
- **Viewer scroll/anchor maths:** 8px track, 2px inset, 20px min thumb, height²/content, 1px slack, pointer cursor, drag maths, normalized centre anchor across View/Compare and resize.
- **Compare split and page order:** 50/50 minus 2px gap, original pane raster-only, current pane owns toggles/scrollbar, strict visible-range clipping, tier swap thumb→full.
- **Viewer interaction geometry:** 8px handles/anchors, 16px rotate stem, 14px gradient squares, 4px hit pad, flip/clamp, 3px drag threshold, modifier routing, 15° rotate snap, marquee maths, gradient endpoint mirroring.
- **Overlay math:** fit binary search, 8px wrap floor, fixed/auto shrink, circular chord layout, caps/line-height/letter-spacing clamps, shadow angle/distance/blur rings, gradient convention, background geometry/radius/warp AABB.
- **Results/layers base styling:** card radius 12, 16/14 padding, 6px inner box, 10/12/11 roles, row palette, selected fill, profile/language option rules, grouped model search, per-row Retranslate/Delete.
- **Translation bar state:** Edit/Translate mode icons/labels/round-trip, base/target picker row layout (when shown), language list, model grouping, empty groups skipped, auto-target rules, profile creation wording.
- **Settings/tab architecture:** tab set/order, search field focus behavior, Project empty state, Manage Models core list/Reset/Close, nested dialog focus restore.
- **Shell/feedback:** tab close/dirty dot/overflow menu wiring, close guard button set/order, autosave button set, update phase copy/percent, error copy/retry, action-bar icon/label/disable gates, onboarding downloads %/Retry/Cancel.
- **Home/onboarding states:** empty/loading/error + Retry wording, Recent/Series filters, group collapse; onboarding model download rows, theme/font controls, translation connect/skip.
- **Theme/controls:** default button variant matches the Iced panel button (rest/hover/pressed/disabled cursor); progress style, switch, tooltip paddings, BGRA boundary, icon asset resolution.

---

## 6. Conflicts and calls that need a human

1. **Onboarding step order (ON-01).** The port's own comments claim "legacy parity"/issue #118 order, but the Iced source and welcome bullets put Models before Preferences. No ADR/plan statement supports the swap. Owner must confirm whether the swap was intentional; if not, it is a HIGH-order regression.
2. **Glyph transforms (VW-14).** Resolved: ADR D6's "native GPUI glyph transforms only" is satisfied to the API's limit. The pinned gpui-pre 0.3.16 paints every glyph sprite with `TransformationMatrix::unit()` (`src/window.rs:5601-5673`), keeps `TextSystem::rasterize_glyph` and `Window.next_frame` `pub(crate)`, and exposes a paint transform only for SVG elements (`elements/svg.rs:69,80`). VW-14 is therefore DELIB, not LAZY; the origins-only ceiling is recorded in section 4 and pinned by `transformed_entries_map_every_glyph_origin` in `viewer/text.rs`.
3. **Font preview (SP-09).** Resolved: the kit Combobox's `SearchableListItem::render` row hook previews every family in its own face, and the editor Styling panel now matches the settings page — per-family previews plus face-gated Bold/Italic and the exclusive switcher. Only the system-font face inventory remains optimistic (recorded above).
4. **Styling settings page (ST-18).** Resolved as a full defaults editor: swatch + picker on every color, gradient defaults for fill/stroke/background, Featured/All-fonts picker over bundled and system families with per-family previews, face-gated Bold/Italic, segmented alignment/case and preset swatch tiles. The remaining differences are recorded in the deliberate/primitive-limited table (system-font face inventory, inline gradient mode, no library/recents/eyedropper in the settings page).
5. **New Project dialog size (NP-02).** Confirm whether the missing `.w/.h` is an oversight or a deliberate kit-native sizing choice; the 448px default demonstrably clips the 8-thumb strip.
6. **Update popup precedence (DL-06).** P7's platform audit says the popup never covers close/autosave/onboarding (true) but does not mention Settings/New Project. Iced suppressed all of them; decide whether stacking over Settings/New Project is acceptable.
7. **Light-mode tab text (TH-02).** This is code-level evidence for part of P7 #248's light-mode legibility row; either fix the token or send it to #248 as a known cause.

---

## 7. Recommended fix order

**Batch 1 — restore missing surfaces (whole-affordance losses).**
SH-01 open splash · SH-02 export overlay + Cancel · VW-01 manual banner + Reset · RES-02 translating indicator/busy gate · ST-13 onboarding replay · DL-06 popup precedence.

**Batch 2 — fix root causes, not instances.**
VW-03 `accent`→`primary` + white handles (also fixes VW-09's marquee invisibility) · TH-01/TH-03 zoom pass · TH-02 light-mode tab token · DL-01/DL-02 footer alignment + danger variant · SH-06/NP-02 modal geometry.

**Batch 3 — restore dropped product controls.**
HM-01 Home series editing · NP-01/NP-03 location + drop zone · SP-01..SP-03 picker inline/SV/library sets · RES-01 base/target rows · ST-01/ST-02 live search · VW-08 double-click edit · VW-09 manual hit gating · LY-02 patch selection feedback.

**Batch 4 — re-apply Iced's visual primitives.**
ST-07 settings cards/headers/separators · TH-04 segmented pills · SH-04 tab chips · VW-02 flush pages · VW-04 loading/failed labels · VW-13 entry icon toolbar · ST-11 aurora wheel · TH-05 scrollbars.

**Batch 5 — layout/state polish.**
ED-01/ED-02 rail/results offsets · ED-04 row heights · VW-05 quick actions · VW-07 snap guides · SP-04..SP-10 picker polish · ON-03..ON-06 onboarding chrome · DL-03..DL-05 copy/notes.

**Batch 6 — low polish.**
The LOW rows in each table (metrics, copy, cursors, menu wording, selected-label tone).

---

## 8. Coverage

Each row is one subagent audit; all were read-only. "Gap" agents were added after the first wave to catch controls that per-surface audits can miss.

| Wave | Surface | Iced inputs | GPUI inputs |
| --- | --- | --- | --- |
| 1 | Shell chrome/overlays | `ui/src/shell`, `ui/src/chrome`, `src/app/view.rs`, `update_popup.rs` | `shell/mod.rs`, `tab_bar.rs`, `title_bar.rs`, `update_dialog.rs`, `aurora.rs`, `menus.rs` |
| 1 | Home | `ui/src/home.rs`, `src/app/home.rs` | `features/home/*` |
| 1 | New Project | `ui/src/new_project.rs`, `src/app/new_project.rs` | `features/home/new_project/*` |
| 1 | Onboarding | `ui/src/onboarding.rs`, `src/app/onboarding.rs` | `features/onboarding/*` |
| 1 | Settings frame/search | `ui/src/settings.rs` chrome, `src/app/settings.rs` | `settings_ui/{view,navigation,search,registry,tabs/mod}` |
| 1 | Settings General/Updates | `ui/src/settings.rs`, `update.rs`, `update_popup.rs` | `tabs/general.rs`, `shell/update_dialog.rs` |
| 2 | Settings Advanced | `ui/src/settings.rs`, `src/app/advanced.rs` | `tabs/advanced.rs` |
| 2 | Settings OCR | `ui/src/settings.rs`, `src/app/ocr.rs` | `tabs/ocr.rs` |
| 2 | Settings Inpaint | `ui/src/settings.rs`, `src/app/inpaint.rs` | `tabs/inpaint.rs` |
| 2 | Settings Styling | `ui/src/settings.rs`, `src/app/styling.rs`, `boot.rs` | `tabs/styling.rs`, `panels/styling/font.rs`, `fonts.rs` |
| 2 | Settings Translation/Connect/Models | `ui/src/settings.rs`, `connect.rs`, `manage_models.rs` | `tabs/translation.rs`, `connect.rs`, `manage_models.rs` |
| 2 | Settings Project | `ui/src/settings.rs`, `src/app/settings.rs` | `tabs/project.rs`, `project_settings.rs` |
| 2 | Editor layout/rail/page list | `ui/src/layout.rs`, `main_area/{view,mode,tiles}`, `toolbar.rs`, `panel/mod.rs` | `project/{layout,editor_view,toolbar,page_list}`, `viewer/{mode_pill,compare}` |
| 2 | Results panel | `ui/src/panel/{results,actions}.rs`, `main_area/edit.rs` | `panels/results/*`, `panels/actions.rs`, `edit_session.rs` |
| 3 | Styling panel | `ui/src/panel/styling.rs` | `panels/styling/*` |
| 3 | Layers panel | `ui/src/panel/{inpaint,mod,actions}.rs` | `panels/layers/*`, `panels/actions.rs` |
| 3 | Viewer composition | `main_area/viewer/*`, `main_area/{view,mode,tiles}` | `viewer/{element,paint_pages,scroll,state,mode_pill,compare,toolbar}` |
| 3 | Viewer text | `main_area/overlay/*`, `color.rs` | `viewer/{text,text_cache,handles,paint_pages}` |
| 3 | Viewer interaction | `viewer/{hit_test,motion,interaction,draw,constants,align}`, `main_area/edit.rs` | `viewer/{hit_test,interaction/*,handles,marquee,context_menu,focus,inline_editor,input}` |
| 3 | Dialogs | `ui/src/dialog/*`, `src/app/{confirm_close,autosave_prompt,error}.rs` | `shell/{close_guard,update_dialog}`, `platform/errors.rs` |
| 3 | Theme/typography | `src/app.rs` theme, `accent.rs`, `scale.rs`, `color.rs`, `background.rs`, `button.rs`, `segmented.rs`, `scroll.rs` | `shell/{theme,aurora}.rs`, panels, repo-wide px audit |
| 3 | Custom widgets | `NeverLiieIcedWidgets/*` | `color_field.rs`, `font.rs`, `presets.rs`, `context_menu.rs`, `title_bar.rs`, settings |
| 3 | States/icons/feedback | `icon.rs`, `loading_bar.rs`, `panel/actions.rs`, `view.rs`, empty states | `progress.rs`, `availability.rs`, `shell/services.rs`, `home/states.rs`, `onboarding/downloads.rs` |
| Gap | Translation/profile UX | `panel/results.rs`, `src/app/translation.rs`, `profile.rs` | `results/{translate_bar,controls,modes}`, `translation.rs` |
| Gap | Page list/thumbnails | `main_area/{tiles,view,mod}`, `viewer/mod.rs` | `page_list.rs`, `page_cache.rs`, `editor_view.rs` |
| Gap | UI-event reachability | `ui/src/event.rs` + views | `crates/app/src` inventory |

**Not audited visually (by design):** engine execution, OCR/inpaint/segment algorithms, mmtl IO, translation provider calls, settings persistence, updater/velopack mechanics, single-instance routing, crash-reporter child, and the Dock persistence schema. P6/P7 own those.

**Residual risk:** this is a static audit. It cannot prove focus-ring contrast, real-window light/dark legibility, IME composition, OS DPI behaviour, or whether a kit component's runtime layout matches its source. P7 #248 and the CI visual tests own those.