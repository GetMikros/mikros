/* A C program that links the shared library of the settings client
 * (MIKSPEC-0109.R13): it proves that the library is installed, loads, and
 * runs the Rust code that it holds. Every check holds with or without an app
 * ID and with or without the settings service: a read gives the fallback
 * that the caller passes, and a call that changes something fails. The
 * program exits with 0, or with the number of the first check that failed. */

#include <mikros/settings_client.h>

#include <string.h>

static void ignore(const mikros_settings_value_t *value, mikros_settings_origin_t origin,
                   void (*function)(void), void *context)
{
    (void)value;
    (void)origin;
    (void)function;
    (void)context;
}

int main(void)
{
    char text[16];
    char list[64];
    size_t count = 99;
    mikros_settings_watch_t watch = 0;
    const char *const fallback[] = { "one", "two" };

    if (mikros_settings_get_int("absent", 42) != 42) {
        return 1;
    }
    if (!mikros_settings_get_bool("absent", true) || mikros_settings_get_bool("absent", false)) {
        return 2;
    }
    if (mikros_settings_get_number("absent", 1.5) != 1.5) {
        return 3;
    }

    if (mikros_settings_get_text("absent", "fallback", text, sizeof text) != 8 ||
        strcmp(text, "fallback") != 0) {
        return 4;
    }
    /* A buffer that is too small gets the start of the text, with a null
     * byte, and the length of the whole text is returned. */
    if (mikros_settings_get_text("absent", "fallback", text, 4) != 8 || strcmp(text, "fal") != 0) {
        return 5;
    }

    size_t needed = mikros_settings_get_list("absent", fallback, 2, list, sizeof list, &count);
    if (needed != 8 || count != 2 || strcmp(list, "one") != 0 || strcmp(list + 4, "two") != 0) {
        return 6;
    }

    if (mikros_settings_set_int("absent", 1) == MIKROS_SETTINGS_OK) {
        return 7;
    }
    if (mikros_settings_reset("absent") == MIKROS_SETTINGS_OK) {
        return 8;
    }
    if (mikros_settings_watch(NULL, NULL, NULL, NULL, &watch) != MIKROS_SETTINGS_UNKNOWN_KEY) {
        return 9;
    }
    if (mikros_settings_unwatch(99999) != MIKROS_SETTINGS_UNKNOWN_KEY) {
        return 10;
    }
    (void)ignore;
    return 0;
}
