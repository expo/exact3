#ifndef EXACT_SDUI_H
#define EXACT_SDUI_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * Threading contract (LLP 1222.000 D4, P12):
 * Every `ExactSduiHost*` handle is single-owner and confined to one serial host queue
 * (e.g., iOS `DispatchQueue.main` or Android UI thread). Never invoke functions on the
 * same `ExactSduiHost*` concurrently from multiple threads.
 */
typedef struct ExactSduiHost ExactSduiHost;

enum {
  EXACT_SDUI_OK = 0,
  EXACT_SDUI_ERR_INVALID_ARG = -1,
  EXACT_SDUI_ERR_PROFILE_MISMATCH = -2,
  EXACT_SDUI_ERR_BUDGET_EXCEEDED = -3,
  EXACT_SDUI_ERR_INVALID_DATA = -4,
  EXACT_SDUI_ERR_BUFFER_TOO_SMALL = -5,
  EXACT_SDUI_ERR_QUARANTINED = -6,
};

ExactSduiHost *exact_sdui_host_create(uint64_t session_id, uint64_t envelope_digest,
                                      float viewport_height_px);
int32_t exact_sdui_set_quarantine_path(ExactSduiHost *host, const uint8_t *path_ptr,
                                       size_t path_len);
void exact_sdui_host_destroy(ExactSduiHost *host);

int32_t exact_sdui_register_component(ExactSduiHost *host, const uint8_t *name_ptr,
                                      size_t name_len);
int32_t exact_sdui_register_action(ExactSduiHost *host, const uint8_t *name_ptr, size_t name_len);

int32_t exact_sdui_mount_x3wd_widget(ExactSduiHost *host, uint32_t arena_id, uint64_t message_id,
                                     uint64_t widget_hash, const uint8_t *frame_ptr,
                                     size_t frame_len, const uint8_t *fallback_ptr,
                                     size_t fallback_len);
int32_t exact_sdui_unmount_arena(ExactSduiHost *host, uint32_t arena_id);
int32_t exact_sdui_widget_set_number_cell(ExactSduiHost *host, uint32_t arena_id, uint16_t cell_idx,
                                          double value);
int32_t exact_sdui_widget_set_bool_cell(ExactSduiHost *host, uint32_t arena_id, uint16_t cell_idx,
                                        bool value);
int32_t exact_sdui_widget_set_string_cell(ExactSduiHost *host, uint32_t arena_id, uint16_t cell_idx,
                                          const uint8_t *value_ptr, size_t value_len);
int32_t exact_sdui_widget_press_node(ExactSduiHost *host, uint32_t arena_id, uint32_t node_idx,
                                     bool user_gesture);
int32_t exact_sdui_widget_take_event(ExactSduiHost *host, uint32_t arena_id, uint8_t *out_ptr,
                                     size_t out_cap, size_t *out_len);
int32_t exact_sdui_widget_lower_chart(ExactSduiHost *host, uint32_t arena_id, uint32_t chart_idx,
                                      float viewport_w, float viewport_h, uint8_t *out_ptr,
                                      size_t out_cap, size_t *out_len);

int32_t exact_sdui_deliver_x3rs_frame(ExactSduiHost *host, uint32_t arena_id, uint64_t stream_id,
                                      const uint8_t *frame_ptr, size_t frame_len);
int32_t exact_sdui_deliver_x3rs_stream(ExactSduiHost *host, uint32_t arena_id, uint64_t stream_id,
                                       const uint8_t *stream_ptr, size_t stream_len);
int32_t exact_sdui_remote_push_begin(ExactSduiHost *host, uint32_t arena_id, uint64_t stream_id,
                                     uint64_t epoch);
int32_t exact_sdui_remote_push_feed(ExactSduiHost *host, uint32_t arena_id, uint64_t stream_id,
                                    const uint8_t *chunk_ptr, size_t chunk_len,
                                    uint32_t *out_applied, uint32_t *out_keepalives);
int32_t exact_sdui_remote_resume_cursor(const ExactSduiHost *host, uint32_t arena_id,
                                        uint8_t *out_has_skeleton, uint64_t *out_epoch,
                                        uint64_t *out_skeleton_id, uint64_t *out_last_seq);
int32_t exact_sdui_remote_invoke_server_action(ExactSduiHost *host, uint32_t arena_id,
                                               uint32_t node_idx, uint8_t *out_name_ptr,
                                               size_t out_name_cap, size_t *out_name_len,
                                               uint64_t *out_digest);
int32_t exact_sdui_remote_set_island_number(ExactSduiHost *host, uint32_t arena_id,
                                            const uint8_t *comp_ptr, size_t comp_len,
                                            const uint8_t *slot_ptr, size_t slot_len,
                                            const uint8_t *key_ptr, size_t key_len, double value);
int32_t exact_sdui_remote_get_island_number(const ExactSduiHost *host, uint32_t arena_id,
                                            const uint8_t *comp_ptr, size_t comp_len,
                                            const uint8_t *slot_ptr, size_t slot_len,
                                            const uint8_t *key_ptr, size_t key_len,
                                            double *out_value);

int32_t exact_sdui_open_artifact_sheet(ExactSduiHost *host, const uint8_t *id_ptr, size_t id_len,
                                       bool large_detent);
int32_t exact_sdui_dismiss_artifact_sheet(ExactSduiHost *host);
int32_t exact_sdui_copy_last_texts_json(const ExactSduiHost *host, uint8_t *out_ptr, size_t out_cap,
                                        size_t *out_len);
int32_t exact_sdui_copy_projected_scene_json(const ExactSduiHost *host, uint8_t *out_ptr,
                                             size_t out_cap, size_t *out_len);
int32_t exact_sdui_copy_arena_projected_scene_json(const ExactSduiHost *host, uint32_t arena_id,
                                                   uint8_t *out_ptr, size_t out_cap,
                                                   size_t *out_len);
int32_t exact_sdui_copy_arena_projected_scene_bin(const ExactSduiHost *host, uint32_t arena_id,
                                                  uint32_t since_revision, uint8_t *out_ptr,
                                                  size_t out_cap, size_t *out_len);
int32_t exact_sdui_copy_arena_leaf_scene(const ExactSduiHost *host, uint32_t arena_id,
                                         uint32_t node_idx, float font_size_pt, uint8_t *out_ptr,
                                         size_t out_cap, size_t *out_len);

#ifdef __cplusplus
}
#endif

#endif
