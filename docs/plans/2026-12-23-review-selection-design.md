# Review selection highlighting

A reviewer can tell which Git hunk or comment the next command will act on. Clicking and keyboard navigation select the same target. The target stays visible while the reviewer reads, copies code or moves focus to chat.

## The same line has two different highlights

Consider an edit that replaces old line 42 with new lines 42–43. A P1 finding covers the new lines.

| Selection | Outline and glow | Gutter and line numbers |
| --- | --- | --- |
| Whole hunk | One rounded cyan outline around the original Git hunk, including context and inline cards | Old 42 glows red. New 42–43 glow green. Unchanged lines keep muted numbers and have no extra stripe beside the outline. |
| P1 on new 42–43 | Only the critical card glows red. The enclosing hunk keeps a faint marker. | Only new 42–43 glow blue and have blue numbers. Old 42 loses its strong highlight. |
| Comment on deleted 42 | The selected card glows in its own accent. | Only old 42 glows blue and has a blue number. New 42 stays unaccented. |
| Comment on unchanged code | The card keeps its own accent. | The verified range gets the same blue highlight, even outside a changed hunk. |
| File, general or unplaced comment | Only the selected card glows. | No inferred range or hunk. |
| File alone or no target | Existing file affordances only. | No selection decoration. |

**Color belongs to the role.** Hunk line colors describe additions and deletions. Blue lines show which code a comment references. The card color tells the reader who wrote it or how severe the finding is. All three are independent.

Keep the diff's red and green row fills, word changes, syntax, plus and minus signs, Find marks and text selection intact. Apply line glow to the gutter stripe and color the matching numbers. Never tint the full row blue. In split view, a replacement can show red on the left and green on the right simultaneously. A selected comment lights only its anchored side. In unified view, distinguish old and new numbers even when they match.

## Card colors

Use the same theme ink that paints the native card header. Each selected card retains its fill, badge, author, actions and provider logo.

| Card in the mockup | Source of glow color |
| --- | --- |
| You, including your own published comment | `card::you_ink(p)` |
| P1 · Critical | `p.danger`, usually red |
| P2 · Warning | `p.warning`, usually amber |
| P3 · Info | `p.info`, usually blue |
| GitLab or GitHub discussion by another author | `p.text`, neutral like the root author, independent of logo color |
| Other supported cards | The actual header ink used by that renderer |

P1–P3 illustrate the existing severity levels. Keep production labels, identities and stored values. A reply by You inside another author's thread leaves the root accent unchanged. When cards share a line, only the selected ID glows.

## Visual specification

The reference is the final **Prototypes/Review glow** playground. The story is local work at design time. These values make the design reproducible without the story. All dimensions are in points.

| Element | Active Review |
| --- | --- |
| Selection blue | Dark `#6CD7FF`, light `#00699F`. Use for the hunk outline and comment range. |
| Hunk | Radius 8. Outer glow at 33% opacity, blur 17, spread 1. Crisp edge at 93%, spread 1. |
| Changed line in selected hunk | 3 pt stripe in `p.diff.add_text` or `p.diff.del_text`. Use that ink for the corresponding number. |
| Line referenced by selected comment | 3 pt blue stripe and blue number, regardless of change kind or card color. |
| Strong stripe | Glow in the stripe color at 70%, blur 9, spread 1. Stop at the code band before a card. |
| Current line | Clicks and keyboard movement show the same 2 pt cyan cursor between the line numbers and the code. Keep the existing background and omit the line outline. |
| Quiet stripe | Only when a comment is selected, show a 1 pt blue marker at 22% on other rows of its enclosing hunk. No glow. |
| Selected card | Radius 8. Draw the header ink from back to front at 48% with blur 20 and spread 1, then 68% with blur 7 and spread 1, then a solid edge with spread 1.25. |

Use **Prototypes/Review selection → Cursor position → B** as the reference. Align the cursor's right edge with the end of the last number column, leaving 12 pt before the code, even when that column is empty on a deletion. In split view, show it only on the active side. The brighter cyan glow falls toward the code and spans the full wrapped line. Keep the cursor, change stripes and their glows inside the hunk outline. The cursor never interrupts the red, green or blue stripe or changes the line number.

The glow is steady. Use ordinary layered shadows. Keep layout, hit areas and scroll height unchanged. Round only the true outer corners. Clip row fills inside the corners and leave room for the halo outside. Never draw a box per row or round a viewport cut. Keep the outline continuous past wrapped lines and comment cards. Never paint over sticky headers or the adjacent file.

When focus moves to chat, retain the target and drop the blurred layers. Keep the relevant outline at 42% with spread 0.9, strong stripes at 48%, quiet stripes at 22% and muted numbers. Restore full intensity without scrolling when focus returns. In forced contrast, use a solid text-color edge, visible stripe widths and the existing change symbols. Omit blur.

## Navigation and lifetime

- Keep one target for the displayed comparison. A file, a whole Git hunk or one comment can be current. Text selection, hover, scroll position and keyboard focus have separate jobs.
- One hunk step matches **Attach hunk**, including all original context between edits. Expanding gaps never extends that boundary. From a comment inside a hunk, next or previous hunk starts beyond that hunk.
- A deliberate row or card click and existing navigation controls update the same target. Preserve drag selection, gutter comment creation, editors, links and card actions. No action fires just because the highlight moved.
- Reveal a new destination once, only as far as necessary below sticky headers. Manual scrolling never moves the target or causes a snap back. Completing a reveal leaves the selection intact.
- Use the displayed session, comparison and path. Resolve comments by stable ID and verified projection. Use the existing local-to-published ID mapping. Resolve a refreshed hunk only on a unique content match in the same file and comparison. Never reuse a row index across versions.
- On collapse or filtering, hide decorations for absent rows. Restore only a still-valid target. Clear a removed or ambiguous target. Ignore stale loads after a new selection or comparison switch. A surviving comment without a reliable range keeps only its card glow.

## Scope and verification

Apply this to desktop Review in single-file, continuous and comments-only modes, including local and request diffs in unified and split layouts. Share the target with keyboard navigation. The playground gallery, sample data, shortcuts and simulated chat button stay in the playground. This design adds no posting behavior, new key bindings, persistence format or lighting dependency.

Build and inspect live. Switch between the hunk, a critical card and a warning on the same line. Repeat on the old side of a deletion. Confirm that only hunk selection gives changes red and green stripes. Check long hunks, multiple cards, light and dark themes, forced contrast, chat focus, refresh and tab switches. The playground demonstrates unified additions. Production verification must also cover split replacements and comments on deleted lines.
