// Whether Hush runs, as the plug-in sees it. Separate from Core Audio so that it is tested alone.
//
// Without Hush the two devices carry no sound, so a call that uses them is silent both ways. The
// plug-in shows them only while Hush runs: apps then fall back to the real microphone and
// speakers by themselves, and return when Hush does.
#pragma once
#include <stdbool.h>
#include <stdint.h>

/* The app beats every 2 seconds. A gap this long means it is gone; a restart is shorter. */
#define HUSH_PRESENCE_GRACE 12.0 /* seconds */

typedef struct {
    /* An app that beats was seen once, now or before a reboot. Older apps never beat: until
     * then the devices always show, as they always did. */
    bool managed;
    uint32_t beat;
    double changed; /* when `beat` last changed, in seconds */
} HushPresence;

/* `beat` is 0 when the app quit or never ran; `writer_pid` is not 0 while an app writes audio. */
static inline bool hush_presence(HushPresence *p, uint32_t beat, uint32_t writer_pid, double now) {
    if (beat == 0) {
        p->beat = 0;
        return !p->managed || writer_pid != 0;
    }
    p->managed = true;
    if (beat != p->beat) {
        p->beat = beat;
        p->changed = now;
    }
    return now - p->changed < HUSH_PRESENCE_GRACE;
}
