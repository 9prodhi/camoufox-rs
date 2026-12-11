# Project Roadmap and Verified Follow-Ups

This document tracks known architectural limitations and verified future work items for `camoufox-rs`.

---

## 1. Closed Shadow Roots

- **Status**: Documented limitation.
- **Context**: In standard DOM, shadow roots created with `{ mode: 'closed' }` do not expose `element.shadowRoot` to JavaScript outside the component. In the isolated world, absent shadow roots and closed shadow roots cannot reliably be distinguished without internal browser engine hooks.
- **Current Behavior**: The `>>>` combinator returns an error: `element at segment N has no open shadow root (absent or closed; cannot pierce)` and wait retries.
- **Follow-up**: Investigate if Juggler or Camoufox internal C++ bindings can expose closed shadow roots for automation inspection.

---

## 2. Rotated and Skewed Iframe Coordinate Transforms

- **Status**: Documented limitation.
- **Context**: Coordinate transformation for scoped pointer events (`click`, `hover`) currently accounts for translation, padding, border width, and axis-aligned scaling factors (`scaleX`, `scaleY`).
- **Current Behavior**: If an iframe or its ancestors have non-axis-aligned CSS transformations (such as `transform: rotate(...)` or `transform: skew(...)`), calculated click coordinates will not match the visual element position.
- **Follow-up**: Implement full 2D affine transformation matrix decomposition for nested frame coordinate calculation.

---

## 3. Protocol-Version Handshake Between Client and Daemon

- **Status**: Quality-of-life improvement.
- **Context**: When a user upgrades `camoufox-rs` client binaries without restarting an active background daemon (`camoufox serve`), new IPC fields (such as `frames: Vec<String>`) may be ignored or rejected by the older daemon process.
- **Current Behavior**: Users must manually run `camoufox shutdown` followed by `camoufox serve` after upgrading.
- **Follow-up**: Add a protocol handshake during initial socket connection (`ping` or hello frame) that negotiates the IPC protocol version and warns the user if the client and daemon versions diverge.

---

## 4. Session History Navigation on `Browser.newPage`

- **Status**: Upstream Juggler limitation.
- **Context**: `Page.goBack` and `Page.goForward` protocol methods are wired to `camoufox back` and `camoufox forward`. However, in pages initialized via `Browser.newPage`, Camoufox/Firefox does not populate standard session history (`history.length === 0`).
- **Current Behavior**: The commands report that no session history entry exists.
- **Follow-up**: Investigate Juggler session history initialization flags or track an in-client navigation stack as a fallback.

---

## 5. Cross-Daemon Profile Locking

- **Status**: Documented limitation.
- **Context**: Firefox does not support concurrent use of a profile directory and it can corrupt the profile.
- **Current Behavior**: Persistent profile reservations are in memory in each daemon's `InstanceManager`. Two daemons on different sockets can both launch on the same canonical profile directory.
- **Follow-up**: Add a filesystem lock, such as `flock` on a lock file in the profile directory, held for the browser's lifetime.

---

## 6. Record/Replay for Popups and Service-Worker Requests

- **Status**: Documented limitation.
- **Context**: Record and replay use a page's network session.
- **Current Behavior**: Record and replay apply to one page, including its subframes. Popups opened from that page are not recorded or replayed; requests handled by a service worker are not intercepted.
- **Follow-up**: Extend record and replay to popup pages and investigate capturing and intercepting service-worker requests.

---

## 7. Camoufox patch: batch held-button moves after the first delivered move when no drag session starts

- **What**: Add browser-side batching for held-button moves after the first delivered move, when no native drag session starts. Preserve the first move that may initiate a drag.
- **Why**: Official v159 serializes held-button moves at one move per refresh frame, unlike hover's coalesced batching; the driver alone cannot close this input-shape gap.
- **Pros**: More realistic held-button motion and less refresh-frame throttling when there is no drag session.
- **Cons**: Requires a Camoufox browser patch and build; must preserve native drag initiation, event ordering and acknowledgements, with browser regression coverage.
- **Context**: F-4, `PageHandler.js:846-849`. Phase 1 measures/documents the drag gap only; it does not assert held-button batching.
- **Depends on**: Task 17.

---

## 8. Generic Per-Case Watchdog for ephyra Browser Properties

- **Status**: Follow-up (decided in the 2026-11-25 eng review, D9).
- **Context**: ephyra has no per-test timeout or process isolation. The planned `pbt/` crate needs a watchdog so Tier 2 (fake Juggler peer) and Tier 3 (real Camoufox) cases cannot hang a run: a per-case deadline that kills and relaunches the browser and still reports the `EPHYRA_REPLAY` seed.
- **Pros / Cons**: one tested helper reusable by any ephyra user who tests a server or subprocess / two copies exist until it is upstreamed, plus ephyra review overhead.
- **Follow-up**: after PR2 (FakePeer) lands, extract pbt's watchdog into a generic helper and propose it to ephyra. Depends on PR2.
