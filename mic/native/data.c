// The weights of RNNoise inside the program. The only C of Better Mic: Blood can't embed a file.
#include <stddef.h>
#include <stdint.h>
#include <string.h>

static const uint8_t weights[] = {
#embed "weights.rnn"
};

// Copies up to `size` bytes of the weights and says how many there are.
size_t mic_weights(uint8_t *to, size_t size) {
    memcpy(to, weights, size < sizeof weights ? size : sizeof weights);
    return sizeof weights;
}