idf_component_register(
    SRCS bridge.c fonts/font_title_56.c fonts/font_title_36.c fonts/font_body_36.c
         fonts/font_body_32.c fonts/font_body_26.c fonts/font_caption_22.c fonts/font_icons_52.c
    INCLUDE_DIRS "."
    REQUIRES nvs_flash esp_wifi esp_netif esp_event esp_http_client esp_http_server esp_timer
             lwip app_update esp_driver_jpeg esp_driver_ppa esp_lcd mbedtls heap esp_lcd_touch_st7123
             espressif__esp_lcd_st7123 esp_lcd_touch_gt911 espressif__bmi270
             espressif__esp_io_expander esp_pm esp_system riscv pthread
)

# IDF owns sdkconfig, the linker, vendor libraries, signing and partitions.
# Each IDF build tree gets independent Rust artifacts (including bindings).
set(rust_target riscv32imafc-esp-espidf)
set(cargo_dir "${CMAKE_CURRENT_BINARY_DIR}/cargo")
set(rust_lib "${cargo_dir}/${rust_target}/release/libsonos_controller.a")
execute_process(COMMAND "${CMAKE_C_COMPILER}" -print-sysroot
    OUTPUT_VARIABLE idf_sysroot OUTPUT_STRIP_TRAILING_WHITESPACE)
add_custom_target(controller_rust
    COMMAND ${CMAKE_COMMAND} -E env
        "IDF_INCLUDES=$<TARGET_PROPERTY:${COMPONENT_LIB},INCLUDE_DIRECTORIES>"
        "IDF_SYSROOT=${idf_sysroot}"
        cargo build --target ${rust_target} --target-dir "${cargo_dir}"
            --features device -Zbuild-std=std,panic_abort --release --locked
    WORKING_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}"
    BYPRODUCTS "${rust_lib}"
    USES_TERMINAL VERBATIM)
add_dependencies(${COMPONENT_LIB} controller_rust)
# Pull in Rust before IDF scans libmain and the vendor archives for symbols.
target_link_options(${COMPONENT_LIB} INTERFACE "LINKER:-u,app_main,--wrap=esp_panic_handler,-u,__wrap_esp_panic_handler" "${rust_lib}")
set_property(TARGET ${COMPONENT_LIB} APPEND PROPERTY INTERFACE_LINK_DEPENDS "${rust_lib}")
