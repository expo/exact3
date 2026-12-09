#ifndef REACT_IBEX_BRIDGE_H
#define REACT_IBEX_BRIDGE_H

#include <stddef.h>
#include <stdint.h>

typedef struct IosSession IosSession;

typedef struct {
    uint32_t node;
    float x;
    float y;
    float w;
    float h;
    uint32_t bg_rgba;
    uint32_t border_rgba;
    float border_width;
    float border_w_t;
    float border_w_r;
    float border_w_b;
    float border_w_l;
    uint32_t border_c_t;
    uint32_t border_c_r;
    uint32_t border_c_b;
    uint32_t border_c_l;
    uint32_t border_style;
    float border_radius;
    uint32_t text_rgba;
    float font_size;
    uint32_t font_weight;
    uint32_t italic;
    uint32_t font_family;
    uint32_t text_decoration;
    uint32_t text_align;
    uint32_t number_of_lines;
    float opacity;
    float translate_x;
    float translate_y;
    float scale_x;
    float scale_y;
    float rotate_deg;
    uint32_t shadow_rgba;
    float shadow_radius;
    float shadow_ox;
    float shadow_oy;
    uint32_t is_button;
    uint32_t is_field;
    uint32_t is_switch;
    uint32_t switch_on;
    uint32_t switch_thumb_rgba;
    uint32_t is_spinner;
    uint32_t spinner_rgba;
    uint32_t is_modal;
    uint32_t resize_mode;
    uint32_t tint_rgba;
    uint32_t has_clip;
    float clip_x;
    float clip_y;
    float clip_w;
    float clip_h;
    const char *text_ptr;
    const char *image_ptr;
} CDrawItem;

typedef struct {
    uint32_t found;
    uint32_t node;
    uint32_t is_field;
    float x;
    float y;
    float w;
    float h;
} CRect;

IosSession *exact_rn_create(float width, float height);
void exact_rn_destroy(IosSession *ptr);
void exact_rn_resize(IosSession *ptr, float width, float height);
void exact_rn_set_color_scheme(IosSession *ptr, uint32_t is_dark);
void exact_rn_open_url(IosSession *ptr, const char *url_utf8);
uint32_t exact_rn_has_timers(IosSession *ptr);
uint32_t exact_rn_tick(IosSession *ptr, double now_ms);
char *exact_rn_pop_native_cmd(IosSession *ptr);
void exact_rn_free_string(char *ptr);
void exact_rn_fire_callback(IosSession *ptr, uint32_t cb_id, const char *payload_utf8);
void exact_rn_set_scroll_y(IosSession *ptr, float y);
float exact_rn_scroll_max_y(const IosSession *ptr);
double exact_rn_boot_ms(const IosSession *ptr);
double exact_rn_last_action_us(const IosSession *ptr);
size_t exact_rn_ibc_bytes(void);
CRect exact_rn_tap(IosSession *ptr, float x, float y);
void exact_rn_set_node_text(IosSession *ptr, uint32_t node, const char *text_utf8);
CRect exact_rn_tap_testid(IosSession *ptr, const char *test_id_utf8);
CRect exact_rn_tap_text(IosSession *ptr, const char *text_utf8);
CRect exact_rn_tap_label(IosSession *ptr, const char *label_utf8);
CRect exact_rn_press_back(IosSession *ptr);
CRect exact_rn_press_scroll_button(IosSession *ptr, size_t index);
CRect exact_rn_type_testid(IosSession *ptr, const char *test_id_utf8, const char *text_utf8);
size_t exact_rn_draw_count(const IosSession *ptr);
const CDrawItem *exact_rn_draw_items(const IosSession *ptr);

#endif
