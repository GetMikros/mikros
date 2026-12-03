/*
 * The client library of the settings service for C (MIKSPEC-0109.R1,
 * MIKSPEC-0109.R14). The accessors that settingsgen writes into
 * settings_accessors.h call these generic functions, with the key of the
 * app that the program has, relative to the app ID. The library keeps one
 * connection for the app and opens it with the first call; a read never
 * fails and never blocks, and a call that changes something returns
 * MIKROS_SETTINGS_UNAVAILABLE when the service does not reply within 5
 * seconds.
 */

#ifndef MIKROS_SETTINGS_CLIENT_H
#define MIKROS_SETTINGS_CLIENT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* MIKROS_SETTINGS_OK for success, and otherwise the number of a
 * SettingsError. */
typedef int32_t mikros_settings_status_t;

#define MIKROS_SETTINGS_OK 0
#define MIKROS_SETTINGS_UNKNOWN_KEY 1
#define MIKROS_SETTINGS_INVALID_VALUE 2
#define MIKROS_SETTINGS_NOT_ALLOWED 3
#define MIKROS_SETTINGS_DENIED 4
#define MIKROS_SETTINGS_NO_SPACE 5
#define MIKROS_SETTINGS_UNAVAILABLE 6
#define MIKROS_SETTINGS_NO_RESOURCES 7

/* The origin of a change that a watcher is told of. */
typedef int32_t mikros_settings_origin_t;

#define MIKROS_SETTINGS_INITIAL 1
#define MIKROS_SETTINGS_SELF 2
#define MIKROS_SETTINGS_OTHER 3

/* A watch, which mikros_settings_watch starts and mikros_settings_unwatch
 * stops. */
typedef uint64_t mikros_settings_watch_t;

/* The longest text of a value, the most items of a list and the longest
 * item, in bytes, without the null byte. */
#define MIKROS_SETTINGS_TEXT_MAX 1024
#define MIKROS_SETTINGS_LIST_MAX 16
#define MIKROS_SETTINGS_ITEM_MAX 64
/* The bytes that a list needs at most, with a null byte after each item. */
#define MIKROS_SETTINGS_LIST_BYTES (MIKROS_SETTINGS_LIST_MAX * (MIKROS_SETTINGS_ITEM_MAX + 1))

/* The kind of the value that a watcher gets. */
#define MIKROS_SETTINGS_BOOL 1
#define MIKROS_SETTINGS_INT 2
#define MIKROS_SETTINGS_NUMBER 3
#define MIKROS_SETTINGS_TEXT 4
#define MIKROS_SETTINGS_LIST 5

/* The value that a watcher gets: the member that the kind names is set. */
typedef struct mikros_settings_value {
    int32_t kind;
    bool boolean;
    int64_t integer;
    double number;
    /* The text, with a null byte. */
    const char *text;
    /* The items of a list, each with a null byte, and their number. */
    const char *const *items;
    size_t count;
} mikros_settings_value_t;

/* What a watch calls: the value, the origin of the change, the function that
 * the caller named and its context. The accessors of settingsgen name the
 * function of their own type, which this function converts back. */
typedef void (*mikros_settings_trampoline_t)(const mikros_settings_value_t *value,
                                             mikros_settings_origin_t origin,
                                             void (*function)(void), void *context);

/* The value of a key, or `fallback` when the service has none. */
bool mikros_settings_get_bool(const char *key, bool fallback);
int64_t mikros_settings_get_int(const char *key, int64_t fallback);
double mikros_settings_get_number(const char *key, double fallback);

/* Writes at most `size` bytes of the text with a null byte last when `size`
 * is above 0, and returns the length of the text without the null byte. */
size_t mikros_settings_get_text(const char *key, const char *fallback, char *buffer, size_t size);

/* Writes the items one after the other, each with its null byte, as far as
 * `size` allows, stores their number in `*count` and returns the number of
 * bytes that the list needs. */
size_t mikros_settings_get_list(const char *key, const char *const *fallback,
                                size_t fallback_count, char *buffer, size_t size, size_t *count);

mikros_settings_status_t mikros_settings_set_bool(const char *key, bool value);
mikros_settings_status_t mikros_settings_set_int(const char *key, int64_t value);
mikros_settings_status_t mikros_settings_set_number(const char *key, double value);
mikros_settings_status_t mikros_settings_set_text(const char *key, const char *value);
mikros_settings_status_t mikros_settings_set_list(const char *key, const char *const *items,
                                                  size_t count);
mikros_settings_status_t mikros_settings_reset(const char *key);

/* Calls `trampoline` with `function` and `context` for each change of the
 * key, and stores the watch in `*watch`. The function runs on a thread of
 * the library, which may not be the one that started the watch, and the
 * value and the strings that it gets are valid until it returns. After
 * mikros_settings_unwatch returns, the function is not running on another
 * thread and is not called again, so the context may be freed; a function may
 * stop its own watch or another one. */
mikros_settings_status_t mikros_settings_watch(const char *key,
                                               mikros_settings_trampoline_t trampoline,
                                               void (*function)(void), void *context,
                                               mikros_settings_watch_t *watch);
mikros_settings_status_t mikros_settings_unwatch(mikros_settings_watch_t watch);

#ifdef __cplusplus
}
#endif

#endif
