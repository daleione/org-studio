//! GPUI 0.3's UIKit backend does not expose its display link. Use its public
//! platform frame callback so the reader can drive the same layout and Metal
//! renderer on ProMotion ticks while scrolling.
use block2::{DynBlock, RcBlock};
use futures_channel::oneshot;
use gpui::*;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle,
    WindowHandle as RawHandle,
};
use std::{
    cell::RefCell,
    ffi::{OsString, c_void},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

unsafe extern "C" {
    fn OrgSetScrollFrame(view: *mut c_void, callback: &DynBlock<dyn Fn()>);
    fn OrgScrollFramesActive(view: *mut c_void) -> bool;
}

macro_rules! forward {
    ($(fn $method:ident(& $($receiver:ident)+ $(, $arg:ident: $ty:ty)* ) $(-> $ret:ty)?;)*) => {
        $(fn $method(& $($receiver)+ $(, $arg: $ty)*) $(-> $ret)? {
            forward!(@call [$($receiver)+] $method($($arg),*))
        })*
    };
    (@call [mut $this:ident] $method:ident($($arg:ident),*)) => { $this.0.$method($($arg),*) };
    (@call [$this:ident] $method:ident($($arg:ident),*)) => { $this.0.$method($($arg),*) };
}

pub(super) fn application() -> Application {
    Application::with_platform(Rc::new(ReaderPlatform(gpui_platform::current_platform(
        false,
    ))))
}

struct ReaderPlatform(Rc<dyn Platform>);
impl Platform for ReaderPlatform {
    fn open_window(
        &self,
        handle: AnyWindowHandle,
        params: WindowParams,
    ) -> Result<Box<dyn PlatformWindow>> {
        Ok(Box::new(ReaderWindow(self.0.open_window(handle, params)?)))
    }
    forward! {
        fn platform_info(&self) -> PlatformInfo;
        fn on_displays_changed(&self, callback: Box<dyn FnMut()>);
        fn background_executor(&self) -> BackgroundExecutor;
        fn foreground_executor(&self) -> ForegroundExecutor;
        fn text_system(&self) -> Arc<dyn PlatformTextSystem>;
        fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>);
        fn quit(&self);
        fn restart(&self, binary_path: Option<PathBuf>, arguments: Vec<OsString>);
        fn activate(&self, ignoring_other_apps: bool);
        fn hide(&self);
        fn hide_other_apps(&self);
        fn unhide_other_apps(&self);
        fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>>;
        fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>>;
        fn active_window(&self) -> Option<AnyWindowHandle>;
        fn window_appearance(&self) -> WindowAppearance;
        fn open_url(&self, url: &str);
        fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>);
        fn register_url_scheme(&self, url: &str) -> Task<Result<()>>;
        fn prompt_for_paths(&self, options: PathPromptOptions) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>>;
        fn prompt_for_new_path(&self, directory: &Path, suggested_name: Option<&str>) -> oneshot::Receiver<Result<Option<PathBuf>>>;
        fn can_select_mixed_files_and_dirs(&self) -> bool;
        fn reveal_path(&self, path: &Path);
        fn open_with_system(&self, path: &Path);
        fn on_quit(&self, callback: Box<dyn FnMut() -> bool>);
        fn on_reopen(&self, callback: Box<dyn FnMut()>);
        fn on_system_wake(&self, callback: Box<dyn FnMut()>);
        fn on_system_sleep(&self, callback: Box<dyn FnMut()>);
        fn prevent_idle_sleep(&self, reason: &str) -> Task<Result<ActivityGuard>>;
        fn on_app_lifecycle(&self, callback: Box<dyn FnMut(AppLifecyclePhase)>);
        fn on_memory_warning(&self, callback: Box<dyn FnMut()>);
        fn set_menus(&self, menus: Vec<Menu>, keymap: &Keymap);
        fn set_dock_menu(&self, menu: Vec<MenuItem>, keymap: &Keymap);
        fn on_app_menu_action(&self, callback: Box<dyn FnMut(&dyn Action)>);
        fn on_will_open_app_menu(&self, callback: Box<dyn FnMut()>);
        fn on_validate_app_menu_command(&self, callback: Box<dyn FnMut(&dyn Action) -> bool>);
        fn app_path(&self) -> Result<PathBuf>;
        fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf>;
        fn set_cursor_style(&self, style: CursorStyle);
        fn hide_cursor_until_mouse_moves(&self);
        fn is_cursor_visible(&self) -> bool;
        fn should_auto_hide_scrollbars(&self) -> bool;
        fn write_to_clipboard(&self, item: ClipboardItem);
        fn read_from_clipboard(&self) -> Option<ClipboardItem>;
        fn write_credentials(&self, url: &str, username: &str, password: &[u8]) -> Task<Result<()>>;
        fn read_credentials(&self, url: &str) -> Task<Result<Option<(String, Vec<u8>)>>>;
        fn delete_credentials(&self, url: &str) -> Task<Result<()>>;
        fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>);
        fn thermal_state(&self) -> ThermalState;
        fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>);
        fn power_mode(&self) -> PowerMode;
        fn on_power_mode_change(&self, callback: Box<dyn FnMut()>);
        fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout>;
        fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper>;
    }
}

struct ReaderWindow(Box<dyn PlatformWindow>);
impl HasWindowHandle for ReaderWindow {
    fn window_handle(&self) -> std::result::Result<RawHandle<'_>, HandleError> {
        self.0.window_handle()
    }
}
impl HasDisplayHandle for ReaderWindow {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        self.0.display_handle()
    }
}
impl PlatformWindow for ReaderWindow {
    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        let Ok(RawWindowHandle::UiKit(handle)) = self.window_handle().map(|handle| handle.as_raw())
        else {
            self.0.on_request_frame(callback);
            return;
        };
        let view = handle.ui_view.as_ptr();
        let callback = Rc::new(RefCell::new(callback));
        let scroll_callback = callback.clone();
        let tick = RcBlock::new(move || {
            scroll_callback.borrow_mut()(RequestFrameOptions::default());
        });
        // UIKit copies the block and delivers it on the main thread. Keep
        // platform recovery and window invalidation requests even during a pan.
        unsafe { OrgSetScrollFrame(view, &tick) };
        self.0.on_request_frame(Box::new(move |options| {
            if options.force_render
                || options.require_presentation
                || !unsafe { OrgScrollFramesActive(view) }
            {
                callback.borrow_mut()(options);
            }
        }));
    }
    forward! {
        fn bounds(&self) -> Bounds<Pixels>;
        fn is_maximized(&self) -> bool;
        fn window_bounds(&self) -> WindowBounds;
        fn content_size(&self) -> Size<Pixels>;
        fn resize(&mut self, size: Size<Pixels>);
        fn scale_factor(&self) -> f32;
        fn appearance(&self) -> WindowAppearance;
        fn display(&self) -> Option<Rc<dyn PlatformDisplay>>;
        fn on_display_changed(&self, callback: Box<dyn FnMut()>);
        fn mouse_position(&self) -> Point<Pixels>;
        fn modifiers(&self) -> Modifiers;
        fn capslock(&self) -> Capslock;
        fn set_input_handler(&mut self, input_handler: PlatformInputHandler);
        fn take_input_handler(&mut self) -> Option<PlatformInputHandler>;
        fn prompt(&self, level: PromptLevel, msg: &str, detail: Option<&str>, answers: &[PromptButton]) -> Option<oneshot::Receiver<usize>>;
        fn activate(&self);
        fn is_active(&self) -> bool;
        fn is_hovered(&self) -> bool;
        fn set_title(&mut self, title: &str);
        fn background_appearance(&self) -> WindowBackgroundAppearance;
        fn set_background_appearance(&self, background_appearance: WindowBackgroundAppearance);
        fn minimize(&self);
        fn zoom(&self);
        fn toggle_fullscreen(&self);
        fn is_fullscreen(&self) -> bool;
        fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>);
        fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>);
        fn visibility(&self) -> WindowVisibility;
        fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>);
        fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>);
        fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>);
        fn on_moved(&self, callback: Box<dyn FnMut()>);
        fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>);
        fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>);
        fn on_close(&self, callback: Box<dyn FnOnce()>);
        fn on_appearance_changed(&self, callback: Box<dyn FnMut()>);
        fn draw(&self, scene: &Scene);
        fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas>;
        fn is_subpixel_rendering_supported(&self) -> bool;
        fn gpu_specs(&self) -> Option<GpuSpecs>;
        fn update_ime_position(&self, bounds: Bounds<Pixels>);
        fn insets(&self) -> WindowInsets;
        fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>);
        fn show_soft_keyboard(&self);
        fn hide_soft_keyboard(&self);
        fn text_input_state_changed(&self, change: TextInputStateChange);
        fn set_text_input_configuration(&mut self, configuration: TextInputConfiguration);
    }
}
