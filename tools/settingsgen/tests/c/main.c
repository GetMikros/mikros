/* The accessors that settingsgen writes in C, over a backend that prints
 * what it is asked and answers with the defaults: the program prints what
 * the accessors do, which the test of the program compares. */

#include "settings_accessors.h"

#include <stdio.h>
#include <string.h>

static mikros_settings_trampoline_t trampoline;
static void (*function)(void);
static void *context;

bool mikros_settings_get_bool(const char *key, bool fallback)
{
    printf("get_bool %s %d\n", key, fallback);
    return fallback;
}

int64_t mikros_settings_get_int(const char *key, int64_t fallback)
{
    printf("get_int %s %lld\n", key, (long long)fallback);
    return fallback;
}

double mikros_settings_get_number(const char *key, double fallback)
{
    printf("get_number %s %.1f\n", key, fallback);
    return fallback;
}

size_t mikros_settings_get_text(const char *key, const char *fallback, char *buffer, size_t size)
{
    printf("get_text %s %s\n", key, fallback);
    snprintf(buffer, size, "%s", fallback);
    return strlen(fallback);
}


/* The list that the service holds, when the test sets one. */
static const char *const *held;
static size_t held_count;

size_t mikros_settings_get_list(const char *key, const char *const *fallback,
                                size_t fallback_count, char *buffer, size_t size, size_t *count)
{
    const char *const *items = held ? held : fallback;
    size_t total = held ? held_count : fallback_count;
    size_t at = 0;
    size_t needed = 0;

    printf("get_list %s %zu\n", key, fallback_count);
    for (size_t i = 0; i < total; i++) {
        size_t bytes = strlen(items[i]) + 1;

        /* The bytes that fit are written, and all of them are counted. */
        if (at + bytes <= size) {
            strcpy(buffer + at, items[i]);
            at += bytes;
        }
        needed += bytes;
    }
    *count = total;
    return needed;
}

mikros_settings_status_t mikros_settings_set_bool(const char *key, bool value)
{
    printf("set_bool %s %d\n", key, value);
    return MIKROS_SETTINGS_OK;
}

mikros_settings_status_t mikros_settings_set_int(const char *key, int64_t value)
{
    printf("set_int %s %lld\n", key, (long long)value);
    return MIKROS_SETTINGS_OK;
}

mikros_settings_status_t mikros_settings_set_number(const char *key, double value)
{
    printf("set_number %s %.1f\n", key, value);
    return MIKROS_SETTINGS_OK;
}

mikros_settings_status_t mikros_settings_set_text(const char *key, const char *value)
{
    printf("set_text %s %s\n", key, value);
    return MIKROS_SETTINGS_OK;
}

mikros_settings_status_t mikros_settings_set_list(const char *key, const char *const *items,
                                                  size_t count)
{
    printf("set_list %s %zu", key, count);
    for (size_t i = 0; i < count; i++) {
        printf(" %s", items[i]);
    }
    printf("\n");
    return MIKROS_SETTINGS_OK;
}

mikros_settings_status_t mikros_settings_reset(const char *key)
{
    printf("reset %s\n", key);
    return MIKROS_SETTINGS_OK;
}

mikros_settings_status_t mikros_settings_watch(const char *key,
                                               mikros_settings_trampoline_t given,
                                               void (*named)(void), void *with,
                                               mikros_settings_watch_t *watch)
{
    printf("watch %s\n", key);
    trampoline = given;
    function = named;
    context = with;
    *watch = 7;
    return MIKROS_SETTINGS_OK;
}

mikros_settings_status_t mikros_settings_unwatch(mikros_settings_watch_t watch)
{
    printf("unwatch %llu\n", (unsigned long long)watch);
    return MIKROS_SETTINGS_OK;
}

static void on_size(int64_t value, mikros_settings_origin_t origin, void *with)
{
    printf("on_size %lld %d %s\n", (long long)value, origin, (const char *)with);
}

static void on_theme(enum mikros_settings_theme value, mikros_settings_origin_t origin, void *with)
{
    (void)with;
    printf("on_theme %d %d\n", value, origin);
}

static void on_layers(const enum mikros_settings_view_layers *items, size_t count,
                      mikros_settings_origin_t origin, void *with)
{
    (void)with;
    printf("on_layers %zu %d", count, origin);
    for (size_t i = 0; i < count; i++) {
        printf(" %d", items[i]);
    }
    printf("\n");
}

static void on_name(const char *value, mikros_settings_origin_t origin, void *with)
{
    (void)with;
    printf("on_name %s %d\n", value, origin);
}

/* What the service reports to the watch that was started last. */
static void report(const mikros_settings_value_t *value)
{
    trampoline(value, MIKROS_SETTINGS_OTHER, function, context);
}

static void reads(void)
{
    char buffer[MIKROS_SETTINGS_TEXT_MAX + 1];
    enum mikros_settings_view_layers items[4];

    printf("size %lld\n", (long long)mikros_settings_size_get());
    printf("notifications %d\n", mikros_settings_notifications_get());
    printf("ratio %.1f\n", mikros_settings_ratio_get());
    printf("type %d\n", mikros_settings_type_get());
    printf("name %zu\n", mikros_settings_name_get(buffer, sizeof buffer));
    printf("theme %d\n", mikros_settings_theme_get());
    size_t count = mikros_settings_view_layers_get(items, 4);
    printf("layers %zu %d\n", count, items[0]);
    printf("wallpaper %zu\n", mikros_settings_wallpaper_get(buffer, sizeof buffer));
}

static void writes(void)
{
    const enum mikros_settings_view_layers two[] = { MIKROS_SETTINGS_VIEW_LAYERS_LIST,
                                                     MIKROS_SETTINGS_VIEW_LAYERS_TILES };

    mikros_settings_size_set(64);
    mikros_settings_theme_set(MIKROS_SETTINGS_THEME_LIGHT);
    mikros_settings_view_layers_set(two, 2);
    mikros_settings_name_set("Ann");
    mikros_settings_size_reset();
}

static void watches(void)
{
    mikros_settings_watch_t watch;
    mikros_settings_value_t value;
    const char *const list[] = { "tiles", "list" };

    memset(&value, 0, sizeof value);
    mikros_settings_size_watch_start(on_size, "ctx", &watch);
    value.kind = MIKROS_SETTINGS_INT;
    value.integer = 7;
    report(&value);
    mikros_settings_size_watch_stop(watch);

    mikros_settings_theme_watch_start(on_theme, NULL, &watch);
    value.kind = MIKROS_SETTINGS_TEXT;
    value.text = "light";
    report(&value);
    value.text = "unknown";
    report(&value);

    mikros_settings_view_layers_watch_start(on_layers, NULL, &watch);
    value.kind = MIKROS_SETTINGS_LIST;
    value.items = list;
    value.count = 2;
    report(&value);

    mikros_settings_name_watch_start(on_name, NULL, &watch);
    value.kind = MIKROS_SETTINGS_TEXT;
    value.text = "Bob";
    report(&value);
}

/* A value that the accessor cannot hold is the default, for a read and
 * for a watch. */
static void unknowns(void)
{
    const char *const bogus[] = { "tiles", "bogus" };
    enum mikros_settings_view_layers items[4];
    mikros_settings_watch_t watch;
    mikros_settings_value_t value;
    size_t count;

    held = bogus;
    held_count = 2;
    count = mikros_settings_view_layers_get(items, 4);
    printf("unknown_layers %zu %d\n", count, items[0]);
    held = NULL;

    /* A list of options that needs more bytes than the buffer holds is the
     * default, not a read past the buffer: 208 items of 5 bytes fill the
     * buffer of 1040 bytes to its end, and 250 are held. The test of the
     * generator checks that the check is in the generated function, since
     * what lies past the buffer cannot be relied on to fail here. */
    const char *many[250];

    for (size_t i = 0; i < 250; i++) {
        many[i] = "list";
    }
    held = many;
    held_count = 250;
    count = mikros_settings_view_layers_get(items, 4);
    printf("big_layers %zu %d\n", count, items[0]);
    held = NULL;

    memset(&value, 0, sizeof value);
    value.kind = MIKROS_SETTINGS_TEXT;
    value.text = "x";
    mikros_settings_size_watch_start(on_size, "ctx", &watch);
    report(&value);

    value.kind = MIKROS_SETTINGS_INT;
    mikros_settings_theme_watch_start(on_theme, NULL, &watch);
    report(&value);
    mikros_settings_name_watch_start(on_name, NULL, &watch);
    report(&value);

    value.kind = MIKROS_SETTINGS_LIST;
    value.items = bogus;
    value.count = 2;
    mikros_settings_view_layers_watch_start(on_layers, NULL, &watch);
    report(&value);
}

int main(void)
{
    reads();
    writes();
    watches();
    unknowns();
    return 0;
}
