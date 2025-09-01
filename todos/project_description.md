Here’s a **high-level design plan** for your macOS overlay watermark application written in **Rust**:

---

# Project: MacOS Watermark Overlay (Rust)

A macOS application that displays a transparent overlay on the screen with a faint watermark logo. The overlay should sit on top of all applications without interfering with input, so users can continue normal usage while the watermark remains visible.

---

## Features

* **Transparent Overlay Layer**

  * Fullscreen transparent window always on top.
  * Allows mouse/keyboard input to pass through (click-through).
* **Watermark Rendering**

  * Semi-transparent logo image positioned at configurable locations (e.g., center, bottom-right, or tiled).
  * Adjustable opacity (default \~5–10%).
* **Multi-Monitor Support**

  * Overlay per display, adapting to screen resolution and scaling.
* **Configuration**

  * JSON/TOML config file for logo path, opacity, position, and monitor selection.
* **Performance**

  * Lightweight GPU-accelerated rendering (via Metal or CoreGraphics wrappers).
  * Minimal CPU/GPU overhead.

---

## Tech Stack

* **Language**: Rust
* **Windowing / UI**:

  * [`winit`](https://github.com/rust-windowing/winit) for window creation & event handling.
  * [`objc2`](https://github.com/madsmtm/objc2) or [`cocoa`](https://crates.io/crates/cocoa) for macOS-specific APIs.
* **Rendering**:

  * [`wgpu`](https://github.com/gfx-rs/wgpu) for GPU-accelerated rendering, OR
  * [`core-graphics`](https://crates.io/crates/core-graphics) for lightweight image drawing.
* **Packaging**:

  * Build as a `.app` bundle using `cargo-bundle`.
  * Optionally sign & notarize for distribution.

---

## Architecture

1. **Overlay Window Manager**

   * Creates a borderless, fullscreen, transparent window per display.
   * Window level set to `kCGDesktopWindowLevel + 1` so it appears above desktop but below critical system UI.
   * Window marked as *non-activating* and *ignores input events*.

2. **Renderer**

   * Loads the watermark image into GPU memory.
   * Blends it with transparency over the window surface.
   * Supports scaling and positioning (e.g., tiled or single logo).

3. **Configuration Loader**

   * Reads config file on startup (logo path, opacity, position).
   * Hot-reload support (optional).

4. **Installer / Distribution**

   * Delivered as a `.dmg` installer containing the `.app` bundle.
   * Drag-and-drop installation.

---

## Privileges

* **Administrator Privileges**:

  * **Not required** for normal use. The program runs as a user-space app.
  * **Required** only if:

    * You want to auto-start at login system-wide (needs LaunchDaemon with root).
    * You want to prevent users from quitting it (requires MDM or system-level policies).

---

## Installation & Startup

1. User downloads `.dmg`.
2. Drag `.app` into `/Applications`.
3. On first launch, macOS will prompt for **Screen Recording permission** (needed to overlay across multiple apps, even though not recording).

   * This is handled in **System Settings → Privacy & Security → Screen Recording**.
4. (Optional) Add to Login Items so the overlay launches on startup.

---

## Development Notes

* macOS restricts "always-on-top overlay" windows from blocking user input; must explicitly enable **click-through** using `NSWindowIgnoresMouseEvents`.
* For transparency: use `NSWindow` with `NSBorderlessWindowMask`, `setOpaque:NO`, and alpha channel.
* To keep performance low, render only when screen changes (static watermark doesn’t need continuous redraw).

---

✅ With this design, you get a lightweight Rust-based app that overlays a watermark on macOS screens without interfering with user activity, and without requiring admin privileges (except for special deployment cases).

---