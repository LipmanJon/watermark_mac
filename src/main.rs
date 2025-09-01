
#![allow(non_snake_case)]

use clap::{Parser, ValueEnum};
use cocoa::appkit::*;
use cocoa::base::{id, nil, NO, YES};
use cocoa::foundation::*;
use core_graphics::context::CGContext;
use core_graphics::data_provider::CGDataProvider;
use core_graphics::image::CGImage;
use core_graphics::geometry::{CGRect, CGPoint, CGSize};
use core_graphics::base::{kCGRenderingIntentDefault, kCGImageAlphaPremultipliedLast, kCGBitmapByteOrderDefault};

extern "C" {
    fn CGShieldingWindowLevel() -> i32;
}
use core_graphics::sys as cg_sys;
use directories::ProjectDirs;
use objc::declare::ClassDecl;
use objc::rc::StrongPtr;
use objc::runtime::{Class, Object, Sel};
use objc::*;
use serde::{Deserialize, Serialize};
use std::fs;
use std::ffi;
use std::os::raw::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Copy, Clone, Debug, ValueEnum, Serialize, Deserialize)]
pub enum Position {
    Center,
    BottomRight,
    TopLeft,
    Tiled,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub image_path: PathBuf,
    #[serde(default = "default_opacity")] pub opacity: f32,
    #[serde(default = "default_scale")] pub scale: f32,
    #[serde(default = "default_position")] pub position: Position,
    #[serde(default)] pub monitors: Vec<String>,
}

fn default_opacity() -> f32 { 0.07 }
fn default_scale() -> f32 { 1.0 }
fn default_position() -> Position { Position::BottomRight }

impl Default for Config {
    fn default() -> Self {
        Self {
            image_path: PathBuf::from("watermark.png"),
            opacity: default_opacity(),
            scale: default_scale(),
            position: default_position(),
            monitors: vec![],
        }
    }
}

#[derive(Parser, Debug)]
#[command(name = "macos-watermark-overlay", about = "Transparent watermark overlay for macOS (Rust)")]
struct Args {
    /// Path to config file (TOML). If omitted, uses ~/.config/macos-watermark-overlay/config.toml
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Override: path to watermark image (PNG/JPG)
    #[arg(long)]
    image: Option<PathBuf>,

    /// Override: opacity 0.0..1.0 (default 0.07)
    #[arg(long)]
    opacity: Option<f32>,

    /// Override: scale multiplier (default 1.0)
    #[arg(long)]
    scale: Option<f32>,

    /// Override: position (center | bottom-right | top-left | tiled)
    #[arg(long, value_enum)]
    position: Option<Position>,
}

#[derive(thiserror::Error, Debug)]
enum WMError {
    #[error("Image decode error: {0}")] Image(String),
    #[error("IO error: {0}")] Io(#[from] std::io::Error),
    #[error("Config error: {0}")] Config(String),
}

// ---------- Utility: Config loading ----------
fn load_or_create_config(args: &Args) -> Result<Config, WMError> {
    let path = if let Some(p) = &args.config {
        p.clone()
    } else {
        let proj = ProjectDirs::from("com", "YourOrg", "macos-watermark-overlay")
            .ok_or_else(|| WMError::Config("Cannot resolve config dir".into()))?;
        let cfg_dir = proj.config_dir();
        fs::create_dir_all(cfg_dir)?;
        cfg_dir.join("config.toml")
    };

    if !path.exists() {
        let mut def = Config::default();
        if let Some(img) = &args.image { def.image_path = img.clone(); }
        if let Some(op) = args.opacity { def.opacity = op; }
        if let Some(sc) = args.scale { def.scale = sc; }
        if let Some(pos) = args.position { def.position = pos; }
        let text = toml::to_string_pretty(&def).map_err(|e| WMError::Config(e.to_string()))?;
        fs::write(&path, text)?;
        Ok(def)
    } else {
        let text = fs::read_to_string(&path)?;
        let mut cfg: Config = toml::from_str(&text).map_err(|e| WMError::Config(e.to_string()))?;
        // CLI overrides file
        if let Some(img) = &args.image { cfg.image_path = img.clone(); }
        if let Some(op) = args.opacity { cfg.opacity = op; }
        if let Some(sc) = args.scale { cfg.scale = sc; }
        if let Some(pos) = args.position { cfg.position = pos; }
        Ok(cfg)
    }
}

// ---------- Image loading to CGImage ----------
fn load_cgimage(path: &Path) -> Result<(CGImage, usize, usize), WMError> {
    let img = image::open(path).map_err(|e| WMError::Image(e.to_string()))?.to_rgba8();
    let (w, h) = img.dimensions();
    let bytes = img.into_raw();

    // Create CGImage from raw RGBA bytes
    let cg_img = CGImage::new(
        w as usize,
        h as usize,
        8, // bits per component
        32, // bits per pixel
        (w as usize) * 4, // bytes per row
        &core_graphics::color_space::CGColorSpace::create_device_rgb(),
        kCGImageAlphaPremultipliedLast | kCGBitmapByteOrderDefault,
        &CGDataProvider::from_buffer(Arc::new(bytes)),
        false,
        kCGRenderingIntentDefault,
    );

    Ok((cg_img, w as usize, h as usize))
}

// ---------- Objective-C NSView subclass for drawing ----------
static mut WATERMARK_VIEW_CLASS: *const Class = 0 as *const Class;

fn ensure_watermark_view_class() -> *const Class {
    unsafe {
        if !WATERMARK_VIEW_CLASS.is_null() { return WATERMARK_VIEW_CLASS; }
        let nsview = class!(NSView);
        let mut decl = ClassDecl::new("WMKWatermarkView", nsview).expect("Unable to declare class");
        // ivars
        decl.add_ivar::<*mut c_void>("_cgImage");
        decl.add_ivar::<u32>("_imgW");
        decl.add_ivar::<u32>("_imgH");
        decl.add_ivar::<f32>("_opacity");
        decl.add_ivar::<u32>("_position"); // Position enum as u32
        decl.add_ivar::<f32>("_scale");

        extern "C" fn isFlipped(_: &Object, _: Sel) -> bool { true } // origin at top-left for simpler math

        extern "C" fn drawRect(this: &Object, _: Sel, rect: NSRect) {
            unsafe {
                let ctx: id = msg_send![class!(NSGraphicsContext), currentContext];
                if ctx == nil { return; }
                let cg_ctx: *mut c_void = msg_send![ctx, CGContext];
                if cg_ctx.is_null() { return; }
                let cg = CGContext::from_existing_context_ptr(cg_ctx as *mut cg_sys::CGContext);

                let img_ptr: *mut c_void = *this.get_ivar("_cgImage");
                if img_ptr.is_null() { return; }
                let cgimg = &*(img_ptr as *const CGImage);
                let img_w: u32 = *this.get_ivar("_imgW");
                let img_h: u32 = *this.get_ivar("_imgH");
                let opacity: f32 = *this.get_ivar("_opacity");
                let position: u32 = *this.get_ivar("_position");
                let scale: f32 = *this.get_ivar("_scale");

                let view_w = rect.size.width as f32;
                let view_h = rect.size.height as f32;
                let mut draw_w = (img_w as f32) * scale;
                let mut draw_h = (img_h as f32) * scale;

                // Clamp for huge retina screens: keep watermark within 50% of width when centered
                if position != 3 { // not tiled
                    let max_w = view_w * 0.5;
                    if draw_w > max_w { let ratio = max_w / draw_w; draw_w *= ratio; draw_h *= ratio; }
                }

                cg.save();
                cg.set_alpha(opacity as f64);

                match position {
                    0 => { // Center
                        let x = (view_w - draw_w) / 2.0;
                        let y = (view_h - draw_h) / 2.0;
                        let r = CGRect::new(&CGPoint::new(x as f64, y as f64), &CGSize::new(draw_w as f64, draw_h as f64));
                        cg.draw_image(r, &cgimg);
                    }
                    1 => { // BottomRight
                        let margin = 24.0f32;
                        let x = view_w - draw_w - margin;
                        let y = view_h - draw_h - margin;
                        let r = CGRect::new(&CGPoint::new(x as f64, y as f64), &CGSize::new(draw_w as f64, draw_h as f64));
                        cg.draw_image(r, &cgimg);
                    }
                    2 => { // TopLeft
                        let margin = 24.0f32;
                        let r = CGRect::new(&CGPoint::new(margin as f64, margin as f64), &CGSize::new(draw_w as f64, draw_h as f64));
                        cg.draw_image(r, &cgimg);
                    }
                    3 => { // Tiled
                        let step_x = (draw_w * 2.0).max(64.0);
                        let step_y = (draw_h * 2.0).max(64.0);
                        let mut y = 0.0f32;
                        while y < view_h {
                            let mut x = 0.0f32;
                            while x < view_w {
                                let r = CGRect::new(&CGPoint::new(x as f64, y as f64), &CGSize::new(draw_w as f64, draw_h as f64));
                                cg.draw_image(r, &cgimg);
                                x += step_x;
                            }
                            y += step_y;
                        }
                    }
                    _ => {}
                }

                cg.restore();
            }
        }

        unsafe {
            decl.add_method(sel!(isFlipped), isFlipped as extern "C" fn(&Object, Sel) -> bool);
            decl.add_method(sel!(drawRect:), drawRect as extern "C" fn(&Object, Sel, NSRect));
        }

        let cls = decl.register();
        WATERMARK_VIEW_CLASS = cls;
        cls
    }
}

fn nsstring(s: &str) -> id { unsafe { NSString::alloc(nil).init_str(s) } }

// ---------- Window creation per screen ----------
struct OverlayWindow {
    window: StrongPtr,
}

fn create_overlay_for_screen(screen: id, cgimg: &CGImage, img_w: usize, img_h: usize, cfg: &Config) -> OverlayWindow {
    unsafe {
        let frame: NSRect = msg_send![screen, frame];

        let style_mask = NSWindowStyleMask::NSBorderlessWindowMask;
        let wnd: id = NSWindow::alloc(nil).initWithContentRect_styleMask_backing_defer_(
            frame,
            style_mask,
            NSBackingStoreBuffered,
            NO,
        );
        wnd.setOpaque_(NO);
        wnd.setBackgroundColor_(NSColor::clearColor(nil));
        wnd.setLevel_((CGShieldingWindowLevel() + 1) as i64); // above normal windows/status windows
        wnd.setCollectionBehavior_(
            NSWindowCollectionBehavior::NSWindowCollectionBehaviorCanJoinAllSpaces
                | NSWindowCollectionBehavior::NSWindowCollectionBehaviorStationary
                | NSWindowCollectionBehavior::NSWindowCollectionBehaviorIgnoresCycle
                | NSWindowCollectionBehavior::NSWindowCollectionBehaviorFullScreenAuxiliary,
        );
        wnd.setHidesOnDeactivate_(NO);
        wnd.setReleasedWhenClosed_(NO);
        wnd.setTitleVisibility_(NSWindowTitleVisibility::NSWindowTitleHidden);
        wnd.setTitlebarAppearsTransparent_(YES);
        wnd.setIgnoresMouseEvents_(YES); // key: click-through

        // Create content view
        let cls = ensure_watermark_view_class();
        let view: id = msg_send![cls, new];
        let _: () = msg_send![view, setWantsBestResolutionOpenGLSurface: YES];
        let _: () = msg_send![view, setWantsLayer: NO]; // We'll draw in drawRect with CoreGraphics
        let content_frame = NSView::frame(wnd.contentView());
        let _: () = msg_send![view, setFrame: content_frame];

        // Initialize ivars
        // We need to store the CGImage in a way we can access it later
        let cgimg_ptr = cgimg as *const CGImage as *mut c_void;
        (*view).set_ivar("_cgImage", cgimg_ptr);
        (*view).set_ivar("_imgW", img_w as u32);
        (*view).set_ivar("_imgH", img_h as u32);
        (*view).set_ivar("_opacity", cfg.opacity);
        let pos_val = match cfg.position { Position::Center => 0, Position::BottomRight => 1, Position::TopLeft => 2, Position::Tiled => 3 };
        (*view).set_ivar("_position", pos_val as u32);
        (*view).set_ivar("_scale", cfg.scale);

        wnd.setContentView_(view);
        wnd.orderFrontRegardless();

        OverlayWindow { window: StrongPtr::retain(wnd) }
    }
}

fn main() {
    unsafe {
        let args = Args::parse();
        let cfg = match load_or_create_config(&args) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("Config error: {e}");
                std::process::exit(1);
            }
        };

        if !cfg.image_path.exists() {
            eprintln!("Watermark image not found at {:?}", cfg.image_path);
            std::process::exit(2);
        }

        let (cgimg, img_w, img_h) = match load_cgimage(&cfg.image_path) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(3);
            }
        };

        let app = NSApp();
        NSApplication::setActivationPolicy_(app, NSApplicationActivationPolicy::NSApplicationActivationPolicyAccessory);

        let screens: id = NSScreen::screens(nil);
        let count: usize = msg_send![screens, count];

        let mut windows: Vec<OverlayWindow> = Vec::new();

        for i in 0..count {
            let screen: id = msg_send![screens, objectAtIndex: i];

            // Optional monitor filtering by localizedName (if provided in cfg.monitors)
            if !cfg.monitors.is_empty() {
                let name: id = msg_send![screen, localizedName];
                let name_str = if name != nil {
                    let c_str: *const u8 = msg_send![name, UTF8String];
                    let c_str = std::ffi::CStr::from_ptr(c_str as *const i8);
                    c_str.to_string_lossy().to_string()
                } else { 
                    String::new() 
                };
                if !cfg.monitors.iter().any(|m| name_str.contains(m)) { continue; }
            }

            let ow = create_overlay_for_screen(screen, &cgimg, img_w, img_h, &cfg);
            windows.push(ow);
        }

        // Fallback: if no windows were created (filter excluded all), create on main screen
        if windows.is_empty() {
            let screen = NSScreen::mainScreen(nil);
            let ow = create_overlay_for_screen(screen, &cgimg, img_w, img_h, &cfg);
            windows.push(ow);
        }

        app.run();

        // Cleanup happens on process exit; StrongPtr drops will release objects.
    }
}