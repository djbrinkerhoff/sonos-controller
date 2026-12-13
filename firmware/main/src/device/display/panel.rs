//! The BSP owns the DSI bus and panel IO for the lifetime of the app.
//! Keep the public handles it returns. The DPI panel and its framebuffer
//! can both change when the ST7121 wakes.
use super::*;
use crate::screen::{Band, HEIGHT, PIXELS, WIDTH};
use std::slice;

const CPU_RECOVERY: u32 = 0x43505552;
const FRAME_BYTES: usize = PIXELS * 2;
struct Driver {
    lcd: bsp_lcd_handles_t,
    teardown: bool,
    fb: *mut u16,
    engine: ppa_client_handle_t,
    done: SemaphoreHandle_t,
    pending: bool,
    cpu: bool,
    failures: u8,
    slow: u32,
    underruns: u32,
    priority: u8,
}

// Only called with the LVGL port lock held. Nothing inside this borrow can
// dispatch LVGL callbacks or re-enter the driver.
fn with_driver<T>(display: *mut lv_display_t, f: impl FnOnce(&mut Driver) -> T) -> T {
    let p = unsafe { lv_display_get_user_data(display) }.cast::<Driver>();
    assert!(!p.is_null());
    unsafe { f(&mut *p) }
}

impl Driver {
    fn framebuffer(panel: esp_lcd_panel_handle_t) -> Result<*mut u16> {
        let mut fb = ptr::null_mut();
        check(
            unsafe { esp_lcd_dpi_panel_get_frame_buffer(panel, 1, &mut fb) },
            "Get DPI framebuffer",
        )?;
        if fb.is_null() {
            return Err("Missing DPI framebuffer".into());
        }
        Ok(fb.cast())
    }
    fn new(lcd: bsp_lcd_handles_t, teardown: bool) -> Result<Self> {
        let fb = Self::framebuffer(lcd.panel)?;
        let done = unsafe { tab5_semaphore() };
        let mut engine = ptr::null_mut();
        let recovered = unsafe {
            let recovered = tab5_cpu_next_boot == CPU_RECOVERY;
            tab5_cpu_next_boot = 0;
            tab5_stream_priority(15);
            recovered
        };
        let cfg = ppa_client_config_t {
            oper_type: PPA_OPERATION_SRM,
            max_pending_trans_num: 4,
            ..Default::default()
        };
        let cpu = recovered
            || done.is_null()
            || unsafe {
                ppa_register_client(&cfg, &mut engine) != 0
                    || ppa_client_register_event_callbacks(engine, &raw const tab5_ppa_callbacks)
                        != 0
            };
        log!(
            "Rotation: {}, ST7121 power saving: {teardown}",
            if cpu { "CPU" } else { "PPA" }
        );
        Ok(Self {
            lcd,
            teardown,
            fb,
            engine,
            done,
            cpu,
            pending: false,
            failures: 0,
            slow: 0,
            underruns: 0,
            priority: 15,
        })
    }
    fn wait(&mut self) {
        if !self.pending {
            return;
        }
        // Only one DMA transfer can be outstanding. The LVGL wait callback
        // runs before the next submission, even with double buffering.
        for _ in 0..20 {
            if unsafe { xQueueSemaphoreTake(self.done, ticks(50)) } == 1 {
                self.pending = false;
                self.failures = 0;
                return;
            }
            self.slow = self.slow.wrapping_add(1);
        }
        // A late ISR could otherwise release a different band or write into
        // a freed panel after sleep. Do not recycle either buffer on timeout.
        log!("PPA did not finish, restarting with CPU rotation");
        unsafe {
            tab5_cpu_next_boot = CPU_RECOVERY;
            esp_restart()
        }
    }
    fn submit(&mut self, band: Band, pixels: *const u16) {
        self.wait();
        if self.fb.is_null() {
            return;
        }
        let seen = unsafe { tab5_underruns() };
        if seen != self.underruns {
            self.underruns = seen;
            log!("Display underruns: {seen}")
        }
        let (w, h) = (band.width as u32, band.height as u32);
        if !self.cpu {
            let mut op = ppa_srm_oper_config_t {
                in_: ppa_in_pic_blk_config_t {
                    buffer: pixels.cast(),
                    pic_w: w,
                    pic_h: h,
                    block_w: w,
                    block_h: h,
                    ..Default::default()
                },
                out: ppa_out_pic_blk_config_t {
                    buffer: self.fb.cast(),
                    buffer_size: FRAME_BYTES as u32,
                    pic_w: HEIGHT as u32,
                    pic_h: WIDTH as u32,
                    block_offset_x: band.dst_x as u32,
                    block_offset_y: band.dst_y as u32,
                    ..Default::default()
                },
                rotation_angle: PPA_SRM_ROTATION_ANGLE_90,
                scale_x: 1.0,
                scale_y: 1.0,
                mode: PPA_TRANS_MODE_NON_BLOCKING,
                user_data: self.done.cast(),
                ..Default::default()
            };
            op.in_.__bindgen_anon_1.srm_cm = PPA_SRM_COLOR_MODE_RGB565;
            op.out.__bindgen_anon_1.srm_cm = PPA_SRM_COLOR_MODE_RGB565;
            if unsafe { ppa_do_scale_rotate_mirror(self.engine, &op) } == 0 {
                self.pending = true;
                return;
            }
            self.failures += 1;
            if self.failures >= 8 {
                self.cpu = true;
                log!("PPA submission failed repeatedly, switching to CPU")
            }
        }
        // LVGL supplies a packed RGB565 band. DMA has released both buffers.
        // Invalidate before a partial CPU write to preserve adjacent DMA pixels.
        unsafe {
            let dest = self.fb.add(band.start());
            esp_cache_msync(dest.cast(), band.span() * 2, TAB5_SYNC_READ as _);
            band.rotate(
                slice::from_raw_parts(pixels, band.width * band.height),
                slice::from_raw_parts_mut(dest, band.span()),
            );
            if esp_cache_msync(dest.cast(), band.span() * 2, TAB5_SYNC_WRITE as _) != 0 {
                log!("Framebuffer writeback failed")
            }
        }
    }
    fn sleep(&mut self) -> Result<()> {
        self.wait();
        check(
            unsafe { esp_lcd_panel_disp_on_off(self.lcd.panel, false) },
            "Display off",
        )?;
        self.fb = ptr::null_mut();
        if self.teardown {
            check(
                unsafe { esp_lcd_panel_del(self.lcd.panel) },
                "Suspend panel",
            )?;
            self.lcd.panel = ptr::null_mut();
            unsafe { tab5_command_mode() }
        }
        Ok(())
    }
    fn wake(&mut self) -> Result<()> {
        if self.lcd.panel.is_null() {
            // The ST7121 retains initialization across DISPOFF. Recreate
            // just its DPI stream with the BSP's native timing and DISPON.
            let mut dpi = esp_lcd_dpi_panel_config_t {
                dpi_clk_src: MIPI_DSI_DPI_CLK_SRC_DEFAULT,
                dpi_clock_freq_mhz: 70.,
                in_color_format: LCD_COLOR_FMT_RGB565,
                num_fbs: CONFIG_BSP_LCD_DPI_BUFFER_NUMS as _,
                video_timing: esp_lcd_video_timing_t {
                    h_size: BSP_LCD_H_RES,
                    v_size: BSP_LCD_V_RES,
                    hsync_back_porch: 40,
                    hsync_pulse_width: 2,
                    hsync_front_porch: 40,
                    vsync_back_porch: 24,
                    vsync_pulse_width: 20,
                    vsync_front_porch: 200,
                },
                ..Default::default()
            };
            dpi.flags.set_use_dma2d(TAB5_DMA2D);
            let mut vendor = st7123_vendor_config_t {
                init_cmds: &raw const tab5_disp_on,
                init_cmds_size: 1,
                ..Default::default()
            };
            vendor.mipi_config.dsi_bus = self.lcd.mipi_dsi_bus;
            vendor.mipi_config.dpi_config = &dpi;
            let mut cfg = esp_lcd_panel_dev_config_t {
                reset_gpio_num: -1,
                bits_per_pixel: BSP_LCD_BITS_PER_PIXEL,
                vendor_config: (&raw mut vendor).cast(),
                ..Default::default()
            };
            cfg.__bindgen_anon_1.rgb_ele_order = LCD_RGB_ELEMENT_ORDER_RGB;
            check(
                unsafe { esp_lcd_new_panel_st7123(self.lcd.io, &cfg, &mut self.lcd.panel) },
                "Recreate panel",
            )?;
            check(unsafe { esp_lcd_panel_init(self.lcd.panel) }, "Start panel")?;
        } else {
            check(
                unsafe { esp_lcd_panel_disp_on_off(self.lcd.panel, true) },
                "Display on",
            )?;
        }
        self.fb = Self::framebuffer(self.lcd.panel)?;
        unsafe { tab5_stream_priority(self.priority) }
        Ok(())
    }
}

unsafe extern "C" fn flush(disp: *mut lv_display_t, area: *const lv_area_t, pixels: *mut u8) {
    let a = unsafe { &*area };
    if let Some(band) = Band::new(a.x1, a.y1, a.x2, a.y2) {
        with_driver(disp, |d| d.submit(band, pixels.cast()));
    }
}
unsafe extern "C" fn wait_for_band(disp: *mut lv_display_t) {
    with_driver(disp, Driver::wait);
    unsafe { lv_display_flush_ready(disp) }
}

pub(super) fn set_sleep(asleep: bool) {
    let disp = unsafe { lv_display_get_default() };
    let result = with_driver(disp, if asleep { Driver::sleep } else { Driver::wake });
    if let Err(e) = result {
        log!("Cannot recover display: {e}");
        unsafe { esp_restart() }
    }
    if !asleep {
        unsafe {
            lv_obj_invalidate(lv_screen_active());
            lv_obj_invalidate(lv_layer_top());
            lv_refr_now(disp);
        }
        with_driver(disp, Driver::wait);
    }
}

pub(in crate::device) fn stats(force_cpu: bool, qos: Option<u8>) -> String {
    let display = unsafe { lv_display_get_default() };
    let out = with_driver(display, |d| {
        if force_cpu {
            d.wait();
            d.cpu = true
        }
        if let Some(p) = qos {
            d.priority = p.min(15);
            unsafe { tab5_stream_priority(d.priority) }
        }
        format!(
            "rotation={} lost={} underruns={} qos={}\n",
            if d.cpu { "cpu" } else { "ppa" },
            d.slow,
            unsafe { tab5_underruns() },
            d.priority
        )
    });
    if force_cpu {
        unsafe {
            lv_obj_invalidate(lv_screen_active());
            lv_obj_invalidate(lv_layer_top());
        }
    }
    out
}

pub(in crate::device) fn snapshot() -> Result<Vec<u16>> {
    with_driver(unsafe { lv_display_get_default() }, |d| {
        d.wait();
        if d.fb.is_null() {
            return Err("Panel asleep".into());
        }
        let mut copy = Vec::new();
        copy.try_reserve_exact(PIXELS)
            .map_err(|_| "No memory for panel image")?;
        unsafe {
            check(
                esp_cache_msync(d.fb.cast(), FRAME_BYTES, TAB5_SYNC_READ as _),
                "Synchronize panel",
            )?;
            let fb = slice::from_raw_parts(d.fb, PIXELS);
            for y in 0..HEIGHT {
                for x in (0..WIDTH).rev() {
                    copy.push(fb[x * HEIGHT + y]);
                }
            }
        }
        Ok(copy)
    })
}

// Match the Tab5 BSP's ST7121 detection and DSI lane rate, using only the
// public I2C APIs. The original ST7123 and GT911 keep the standard rate.
fn st7121() -> Result<bool> {
    let mut cfg = esp_lcd_panel_io_i2c_config_t {
        dev_addr: TAB5_TOUCH_A,
        scl_speed_hz: 100000,
        control_phase_bytes: 1,
        lcd_cmd_bits: 16,
        ..Default::default()
    };
    cfg.flags.set_disable_control_phase(1);
    unsafe {
        let bus = bsp_i2c_get_handle();
        if i2c_master_probe(bus, TAB5_TOUCH_A as _, 100) != 0 {
            return Ok(false);
        }
        let mut io = ptr::null_mut();
        check(
            esp_lcd_new_panel_io_i2c_v2(bus, &cfg, &mut io),
            "Touch probe",
        )?;
        let mut version = 0u8;
        let read = esp_lcd_panel_io_rx_param(io, 0, (&raw mut version).cast(), 1);
        esp_lcd_panel_io_del(io);
        check(read, "Touch firmware version")?;
        Ok(version == 1)
    }
}
pub(super) fn install() -> Result<*mut lv_indev_t> {
    const _: () = assert!(
        BSP_LCD_H_RES == HEIGHT as u32
            && BSP_LCD_V_RES == WIDTH as u32
            && BSP_LCD_BITS_PER_PIXEL == 16
            && LV_DRAW_BUF_STRIDE_ALIGN == 1
    );
    let is_st7121 = st7121()?;
    let mut config = bsp_display_config_t::default();
    config.dsi_bus.lane_bit_rate_mbps = if is_st7121 {
        965
    } else {
        BSP_LCD_MIPI_DSI_LANE_BITRATE_MBPS
    };
    let mut lcd = bsp_lcd_handles_t::default();
    unsafe {
        check(
            bsp_display_new_with_handles(&config, &mut lcd),
            "Create panel",
        )?;
        check(
            esp_lcd_panel_disp_on_off(lcd.panel, true),
            "Turn display on",
        )?;
        let driver = Driver::new(lcd, is_st7121)?;
        let size = BSP_LCD_H_RES * CONFIG_BSP_LCD_DRAW_BUF_HEIGHT * 2;
        let allocate = || {
            heap_caps_aligned_alloc(
                128,
                (size as usize).next_multiple_of(128),
                MALLOC_CAP_INTERNAL | MALLOC_CAP_DMA,
            )
        };
        let (first, second) = (allocate(), allocate());
        if first.is_null() || second.is_null() {
            return Err("No DMA memory for display buffers".into());
        }
        let disp = lv_display_create(BSP_LCD_H_RES as _, BSP_LCD_V_RES as _);
        if disp.is_null() {
            return Err("Cannot create display".into());
        }
        // All three allocations live until reset. The LVGL task serializes
        // every driver call, including both callbacks below.
        lv_display_set_user_data(disp, Box::into_raw(Box::new(driver)).cast());
        lv_display_set_color_format(disp, LV_COLOR_FORMAT_RGB565);
        lv_display_set_buffers(disp, first, second, size, LV_DISPLAY_RENDER_MODE_PARTIAL);
        lv_display_set_flush_cb(disp, Some(flush));
        lv_display_set_flush_wait_cb(disp, Some(wait_for_band));
        lv_display_set_rotation(disp, LV_DISPLAY_ROTATION_90);
        let mut handle = ptr::null_mut();
        check(
            bsp_touch_new(ptr::null(), &mut handle),
            "Start touch controller",
        )?;
        let input = lvgl_port_add_touch(&lvgl_port_touch_cfg_t {
            disp,
            handle,
            ..Default::default()
        });
        if input.is_null() {
            return Err("Cannot attach touch controller".into());
        }
        Ok(input)
    }
}
pub(in crate::device) fn power_mode() -> Result<u8> {
    with_driver(unsafe { lv_display_get_default() }, |d| {
        if d.fb.is_null() {
            return Err("Display asleep".into());
        }
        let mut mode = 0u8;
        check(
            unsafe { esp_lcd_panel_io_rx_param(d.lcd.io, 0x0a, (&raw mut mode).cast(), 1) },
            "Read power mode",
        )?;
        Ok(mode)
    })
}
