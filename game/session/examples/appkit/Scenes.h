#include <stdbool.h>
#include <stdint.h>

typedef struct GameScene GameScene;
typedef struct { uint64_t tick; uint32_t x, coins; } ScenePicture;

GameScene *scene_start(uint64_t seed);
bool scene_focus(GameScene *scene, bool focused);
bool scene_key(GameScene *scene, uint16_t key_code, bool down);
int64_t scene_advance(GameScene *scene, uint64_t now_ns);
bool scene_present(GameScene *scene, ScenePicture *out);
void scene_close(GameScene *scene);
