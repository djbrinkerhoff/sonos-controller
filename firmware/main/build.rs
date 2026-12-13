#[cfg(not(any(feature = "device", feature = "ui-test")))]
fn main() {}

#[cfg(any(feature = "device", feature = "ui-test"))]
use std::{env, path::PathBuf};

#[cfg(feature = "device")]
fn headers() -> bindgen::Builder {
    assert_eq!(env::var("TARGET").unwrap(), "riscv32imafc-esp-espidf");
    println!("cargo:rerun-if-env-changed=IDF_INCLUDES");
    println!("cargo:rerun-if-env-changed=IDF_SYSROOT");
    let includes = env::var("IDF_INCLUDES").expect("Build firmware with tools/idf.sh");
    let config = includes
        .split(';')
        .map(|p| PathBuf::from(p).join("sdkconfig.h"))
        .find_map(|p| std::fs::read_to_string(p).ok())
        .expect("IDF sdkconfig.h");
    println!("cargo:rustc-check-cfg=cfg(tab5_profiler)");
    if ["LV_USE_PROFILER", "LV_USE_PROFILER_BUILTIN"]
        .iter()
        .all(|key| config.contains(&format!("#define CONFIG_{key} 1")))
    {
        println!("cargo:rustc-cfg=tab5_profiler");
    }
    bindgen::Builder::default()
        .header("bridge.h")
        .clang_args([
            "--target=riscv32-unknown-elf",
            "-march=rv32imafc",
            "-mabi=ilp32f",
            "-DESP_PLATFORM",
            "-DLV_CONF_INCLUDE_SIMPLE",
            "-D_GNU_SOURCE",
            "-DSOC_MMU_PAGE_SIZE=CONFIG_MMU_PAGE_SIZE",
            "-DSOC_XTAL_FREQ_MHZ=CONFIG_XTAL_FREQ",
            "-DMBEDTLS_CONFIG_FILE=\"mbedtls/esp_config.h\"",
            "-Wno-unknown-attributes",
        ])
        .clang_args(includes.split(';').map(|p| format!("-I{p}")))
        .clang_arg(format!(
            "-isystem{}/include",
            env::var("IDF_SYSROOT").unwrap()
        ))
}

#[cfg(all(feature = "ui-test", not(feature = "device")))]
fn headers() -> bindgen::Builder {
    use std::process::Command;
    let source = "../../tests/lvgl";
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("lvgl");
    println!("cargo:rerun-if-changed={source}");
    println!("cargo:rerun-if-changed=fonts");
    assert!(
        Command::new("cmake")
            .args(["-S", source, "-B"])
            .arg(&out)
            .arg("-DCMAKE_BUILD_TYPE=Release")
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("cmake")
            .arg("--build")
            .arg(&out)
            .args(["--parallel", "6"])
            .status()
            .unwrap()
            .success()
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=controller_ui");
    bindgen::Builder::default().header("ui.h").clang_args([
        "-DLV_CONF_INCLUDE_SIMPLE",
        "-I../../tests/lvgl",
        "-I../managed_components/lvgl__lvgl",
        "-I../managed_components/lvgl__lvgl/src",
    ])
}

#[cfg(any(feature = "device", feature = "ui-test"))]
fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    headers()
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .allowlist_var("tab5_.*")
        .allowlist_var("CONFIG_BSP_.*")
        .allowlist_type("esp_pm_config_t|st7123_.*|panic_info_t|RvExcFrame")
        .allowlist_function("pcTaskGetName")
        .allowlist_function("lvgl_port_.*")
        .allowlist_function("heap_caps_.*")
        .generate_comments(false)
        .allowlist_function("(tab5_|bsp_|nvs_|esp_|httpd_|lv_|lodepng_|jpeg_|bmi270_|gpio_|i2c_master_|ppa_|xTask|vTask|xQueue|xEventGroup|uxTask).*")
        .allowlist_var("(TAB5_|CONFIG_TAB5_|CONFIG_ESP_DEFAULT_CPU_FREQ_MHZ|CONFIG_FREERTOS_HZ|LV_|BSP_|ESP_|MALLOC_CAP_|WIFI_|IP_EVENT|HTTP_|HTTPD_|JPEG_|PPA_|IO_EXPANDER_|BMI270_|font_).*")
        .prepend_enum_name(false)
        .derive_default(true)
        .derive_debug(false)
        .layout_tests(false)
        .generate().expect("generate ESP-IDF and LVGL bindings")
        .write_to_file(out.join("bindings.rs")).unwrap();
}
