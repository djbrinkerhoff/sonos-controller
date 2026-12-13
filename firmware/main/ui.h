#pragma once
#include "lvgl.h"
#include "misc/cache/instance/lv_image_cache.h"

unsigned lodepng_decode32(unsigned char **out, unsigned *w, unsigned *h, const unsigned char *in, size_t size);

LV_FONT_DECLARE(font_title_56)
LV_FONT_DECLARE(font_title_36)
LV_FONT_DECLARE(font_body_36)
LV_FONT_DECLARE(font_body_32)
LV_FONT_DECLARE(font_body_26)
LV_FONT_DECLARE(font_caption_22)
LV_FONT_DECLARE(font_icons_52)
