// The icons of the app inside the program, as a font: Blood can't embed a file.
#include <stddef.h>
#include <stdint.h>
#include <string.h>

static const uint8_t icons[] = {
#embed "../fonts/icons.ttf"
};

// Copies up to `size` bytes and says how many there are.
size_t app_icons(uint8_t *to, size_t size) {
    memcpy(to, icons, size < sizeof icons ? size : sizeof icons);
    return sizeof icons;
}