/* A static C program for the C library tests. It prints a greeting
 * for its first argument to standard output, and exits with 0 when it
 * was given exactly one argument and every check below passed, and with
 * the number of the first check that failed otherwise. */

#define _GNU_SOURCE
#include <errno.h>
#include <dirent.h>
#include <fcntl.h>
#include <limits.h>
#include <mikros/abi.h>
#include <mikros/syscalls.h>

#include <poll.h>
#include <sys/select.h>
#include <pthread.h>
#include <semaphore.h>
#include <setjmp.h>
#include <signal.h>
#include <spawn.h>
#include <stdatomic.h>

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/mman.h>
#include <sys/stat.h>

#include <sys/syscall.h>
#include <sched.h>
#include <sys/sysinfo.h>
#include <sys/timerfd.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

/* A file of the boot image, and what it holds. */
#define GREETING "/system/share/hello/greeting.txt"
#define GREETING_TEXT "a greeting from the boot file system\n"

static int64_t ns(struct timespec ts)
{
	return ts.tv_sec * 1000000000 + ts.tv_nsec;
}

/* The C library's monotonic clock lies between two readings of the
 * system call's. */
static int monotonic_agrees(void)

{
	int64_t before = 0, after = 0;
	struct timespec ts;
	if (mikros_clock_get_monotonic(&before) != 0 || before <= 0)
		return 0;
	if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0)
		return 0;
	if (mikros_clock_get_monotonic(&after) != 0)
		return 0;
	return before <= ns(ts) && ns(ts) <= after && ts.tv_nsec < 1000000000;
}

static int cpu_time_counts(clockid_t clock)
{
	struct timespec ts;
	return clock_gettime(clock, &ts) == 0 && ns(ts) > 0;
}

/* The parent's directory has no time service at the first request, so
 * the time of day is not known yet; at the next it hands out a time
 * page whose offset is UTC_OFFSET. */
#define UTC_OFFSET (1704067200 * (int64_t)1000000000)

static int realtime_waits_for_the_time_page(void)
{
	struct timespec ts;
	errno = 0;
	return clock_gettime(CLOCK_REALTIME, &ts) == -1 && errno == EAGAIN;
}

static int realtime_from_the_time_page(void)
{
	int64_t before = 0, after = 0;
	struct timespec ts;
	if (mikros_clock_get_monotonic(&before) != 0)
		return 0;

	if (clock_gettime(CLOCK_REALTIME, &ts) != 0)
		return 0;
	if (mikros_clock_get_monotonic(&after) != 0)
		return 0;
	int64_t monotonic = ns(ts) - UTC_OFFSET;
	return before <= monotonic && monotonic <= after;
}

/* Standard I/O reads the file. */
static int stdio_reads_a_file(void)
{
	char line[64];
	FILE *f = fopen(GREETING, "r");
	if (!f)
		return 0;
	int read = fgets(line, sizeof line, f) != 0;
	fclose(f);
	return read && strcmp(line, GREETING_TEXT) == 0;
}

/* The offset of a descriptor is shared with its duplicates, and pread
 * reads at an offset of its own. */
static int descriptors_share_offsets(void)

{
	char part[6] = {0};
	int fd = open("/system/share/../share/./hello/greeting.txt", O_RDONLY);
	if (fd < 0)
		return 0;
	int copy = dup(fd);
	int ok = copy > fd
		&& lseek(fd, 0, SEEK_END) == (off_t)strlen(GREETING_TEXT)

		&& lseek(fd, 2, SEEK_SET) == 2
		&& lseek(copy, 0, SEEK_CUR) == 2
		&& pread(fd, part, 5, 2) == 5 && strcmp(part, "greet") == 0
		&& lseek(copy, 0, SEEK_CUR) == 2
		&& read(copy, part, 5) == 5 && strcmp(part, "greet") == 0
		&& lseek(fd, 0, SEEK_CUR) == 7;
	close(copy);
	close(fd);
	return ok;
}

static int open_fails_as_it_should(void)
{
	char byte;
	errno = 0;
	if (open("/system/share/hello/missing", O_RDONLY) != -1 || errno != ENOENT)
		return 0;
	/* The boot file system is read-only. */
	errno = 0;
	if (open(GREETING, O_WRONLY) != -1 || errno != EACCES)

		return 0;
	int dir = open("/system/share", O_RDONLY | O_DIRECTORY);
	if (dir < 0)
		return 0;
	errno = 0;
	int ok = read(dir, &byte, 1) == -1 && errno == EISDIR;
	close(dir);
	errno = 0;
	return ok && open(GREETING, O_RDONLY | O_DIRECTORY) == -1 && errno == ENOTDIR;
}

static int close_on_exec_is_kept(void)
{
	int fd = open(GREETING, O_RDONLY | O_CLOEXEC);
	if (fd < 0)
		return 0;
	int ok = fcntl(fd, F_GETFD) == FD_CLOEXEC
		&& fcntl(fd, F_SETFD, 0) == 0 && fcntl(fd, F_GETFD) == 0;
	close(fd);
	return ok && fcntl(fd, F_GETFD) == -1 && errno == EBADF;
}

/* stat, fstat and fstatat agree on a file and its directory, and a
   stream is a pipe. */
static int stat_reports_attributes(void)

{
	struct stat st, dir, opened, at, out;
	if (stat(GREETING, &st) != 0 || !S_ISREG(st.st_mode)
	    || (st.st_mode & 07777) != 0755
	    || st.st_size != (off_t)strlen(GREETING_TEXT) || st.st_nlink < 1
	    || st.st_ino == 0 || st.st_blksize != 4096)
		return 0;
	if (stat("/system/share/hello", &dir) != 0 || !S_ISDIR(dir.st_mode)
	    || dir.st_dev != st.st_dev || dir.st_ino == st.st_ino)
		return 0;
	int fd = open(GREETING, O_RDONLY);
	int dirfd = open("/system/share/hello", O_RDONLY | O_DIRECTORY);

	int ok = fd >= 0 && dirfd >= 0 && fstat(fd, &opened) == 0
		&& opened.st_ino == st.st_ino && opened.st_dev == st.st_dev
		&& opened.st_size == st.st_size
		&& fstatat(dirfd, "greeting.txt", &at, 0) == 0
		&& at.st_ino == st.st_ino && lstat(GREETING, &at) == 0
		&& S_ISREG(at.st_mode) && fstat(1, &out) == 0
		&& S_ISFIFO(out.st_mode);
	close(fd);
	close(dirfd);
	return ok && stat("/system/share/hello/missing", &at) == -1
		&& errno == ENOENT;
}

/* A listing has each entry once, without . and .., with its type, and
   seekdir returns to where telldir was. */
static int directory_lists_its_entries(void)

{
	DIR *d = opendir("/system/share/hello");
	if (!d)
		return 0;
	int seen = 0, count = 0;
	long second = -1;
	char again[256] = "";
	struct dirent *e;

	while ((e = readdir(d))) {
		if (count++ == 0)
			second = telldir(d);
		if (strcmp(e->d_name, "greeting.txt") == 0 && e->d_type == DT_REG)
			seen |= 1;
		else if (strcmp(e->d_name, "near") == 0 && e->d_type == DT_LNK)

			seen |= 2;
		else if (strcmp(e->d_name, "far") == 0 && e->d_type == DT_LNK)
			seen |= 4;
		else
			seen |= 8;
		if (count == 2)
			strcpy(again, e->d_name);
	}

	seekdir(d, second);
	e = readdir(d);
	int ok = seen == 7 && count == 3 && e && strcmp(e->d_name, again) == 0;
	closedir(d);
	return ok;
}

/* The current directory resolves relative paths, and changes only to a
   directory. */
static int current_directory_moves(void)

{
	char cwd[64];
	if (!getcwd(cwd, sizeof cwd) || strcmp(cwd, "/") != 0)
		return 0;
	int dirfd = open("/system/share/hello", O_RDONLY | O_DIRECTORY);
	if (dirfd < 0 || chdir("/system/share/hello/") != 0
	    || !getcwd(cwd, sizeof cwd) || strcmp(cwd, "/system/share/hello") != 0)
		return 0;
	struct stat st;

	int ok = stat("greeting.txt", &st) == 0 && S_ISREG(st.st_mode)
		&& chdir("greeting.txt") == -1 && errno == ENOTDIR
		&& getcwd(cwd, 4) == 0 && errno == ERANGE && chdir("..") == 0
		&& getcwd(cwd, sizeof cwd) && strcmp(cwd, "/system/share") == 0
		&& fchdir(dirfd) == 0 && getcwd(cwd, sizeof cwd)
		&& strcmp(cwd, "/system/share/hello") == 0;
	close(dirfd);
	return chdir("/") == 0 && ok;
}

/* readlink returns a link's target, and stat follows links that the
   server follows and links it redirects. */
static int links_resolve(void)

{
	char target[32];
	struct stat file, near, far, link;
	ssize_t n = readlink("/system/share/hello/near", target, sizeof target);
	if (n != 12 || memcmp(target, "greeting.txt", 12) != 0)
		return 0;
	if (readlink("/system/share/hello/far", target, 4) != 4
	    || memcmp(target, "/sys", 4) != 0)

		return 0;
	if (readlink(GREETING, target, sizeof target) != -1 || errno != EINVAL)
		return 0;
	return stat(GREETING, &file) == 0 && stat("/system/share/hello/near", &near) == 0
		&& stat("/system/share/hello/far", &far) == 0
		&& near.st_ino == file.st_ino && far.st_ino == file.st_ino
		&& lstat("/system/share/hello/far", &link) == 0 && S_ISLNK(link.st_mode)
		&& link.st_ino != file.st_ino;
}

/* A file maps privately, a private copy keeps its changes from the file,
   and a mapping longer than the file reserves the rest, which can be
   mapped over. */
static int files_map(void)

{
	size_t n = strlen(GREETING_TEXT);
	int fd = open(GREETING, O_RDONLY);
	int dirfd = open("/system/share/hello", O_RDONLY | O_DIRECTORY);
	if (fd < 0 || dirfd < 0)
		return 0;
	char *view = mmap(0, n, PROT_READ, MAP_PRIVATE, fd, 0);

	char *copy = mmap(0, n, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd, 0);
	char *span = mmap(0, 3 * 4096, PROT_READ, MAP_PRIVATE, fd, 0);
	if (view == MAP_FAILED || copy == MAP_FAILED || span == MAP_FAILED)
		return 0;
	copy[0] = 'A';
	char first = 0;
	char *over = mmap(span + 4096, 4096, PROT_READ | PROT_WRITE,
			  MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS, -1, 0);

	int ok = memcmp(view, GREETING_TEXT, n) == 0
		&& memcmp(span, GREETING_TEXT, n) == 0 && copy[0] == 'A'
		&& view[0] == 'a' && pread(fd, &first, 1, 0) == 1 && first == 'a'
		&& over == span + 4096 && (over[0] = 1, over[0] == 1);

	ok = ok && mmap(0, n, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0) == MAP_FAILED
		&& errno == EACCES
		&& mmap(0, n, PROT_READ, MAP_PRIVATE, fd, 1) == MAP_FAILED
		&& errno == EINVAL
		&& mmap(0, n, PROT_READ, MAP_PRIVATE, dirfd, 0) == MAP_FAILED
		&& errno == ENODEV;
	/* Adding the right to write to a private mapping of the file gives it
	   a copy of its pages, whose changes the file does not see, also
	   when the mapping runs past the end of the file. */
	char *late = mmap(0, 3 * 4096, PROT_READ, MAP_PRIVATE, fd, 0);

	ok = ok && late != MAP_FAILED
		&& mprotect(late, 3 * 4096, PROT_READ | PROT_WRITE) == 0;
	if (ok) {
		late[0] = 'Z';
		late[4096 + 5] = 7;
		first = 0;
		ok = late[1] == GREETING_TEXT[1] && late[4096 + 5] == 7
			&& memcmp(late + 1, GREETING_TEXT + 1, n - 1) == 0
			&& pread(fd, &first, 1, 0) == 1 && first == 'a';
	}

	/* A mapping that can run maps the object that is run from, and one
	   that cannot is not made to run afterwards. */
	char *run = mmap(0, n, PROT_READ | PROT_EXEC, MAP_PRIVATE, fd, 0);

	ok = ok && run != MAP_FAILED && memcmp(run, GREETING_TEXT, n) == 0
		&& mprotect(view, 4096, PROT_READ | PROT_EXEC) == -1
		&& errno == EACCES;
	if (run != MAP_FAILED)
		munmap(run, n);
	munmap(late, 3 * 4096);

	munmap(view, n);
	munmap(copy, n);
	munmap(span, 3 * 4096);
	close(fd);
	close(dirfd);
	return ok;
}

/* access asks for the rights of its mode, which the boot file system
   grants for reading and executing only. */
static int access_checks_rights(void)

{
	int dirfd = open("/system/share/hello", O_RDONLY | O_DIRECTORY);
	int ok = dirfd >= 0 && access(GREETING, F_OK) == 0
		&& access(GREETING, R_OK | X_OK) == 0
		&& access(GREETING, W_OK) == -1 && errno == EACCES
		&& access("/system/share/hello/missing", F_OK) == -1 && errno == ENOENT
		&& access(GREETING, 8) == -1 && errno == EINVAL
		&& faccessat(dirfd, "greeting.txt", R_OK, 0) == 0
		&& faccessat(AT_FDCWD, "/system/share/hello/far", F_OK,
			     AT_SYMLINK_NOFOLLOW) == 0
		&& faccessat(dirfd, "near", R_OK, AT_EACCESS) == 0;

	close(dirfd);
	return ok;
}

/* A futex wait fails at once on another value and when its timeout
   passes, and a wake with no waiters wakes none. */
static int futexes_wait_and_wake(void)

{
	enum { WAIT = 0, WAKE = 1, PRIVATE = 128 };
	static int word = 1;
	struct timespec timeout = { 0, 10000000 }, start, end;
	if (syscall(SYS_futex, &word, WAIT | PRIVATE, 0, 0) != -1)
		return 0;
	clock_gettime(CLOCK_MONOTONIC, &start);

	if (syscall(SYS_futex, &word, WAIT, 1, &timeout) != -1 || errno != ETIMEDOUT)
		return 0;
	clock_gettime(CLOCK_MONOTONIC, &end);
	struct timespec bad = { 0, 1000000000 };
	return ns(end) - ns(start) >= 10000000
		&& syscall(SYS_futex, &word, WAIT, 1, &bad) == -1 && errno == EINVAL
		&& syscall(SYS_futex, &word, WAKE | PRIVATE, 1) == 0;
}

static _Thread_local int tls_word = 5;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t changed = PTHREAD_COND_INITIALIZER;
static long counter;
static int turn;
static sem_t detached_done;

static void *count(void *arg)
{
	tls_word = (int)(long)arg;
	for (int i = 0; i < 10000; i++) {
		pthread_mutex_lock(&lock);
		counter++;
		pthread_mutex_unlock(&lock);
	}
	return (void *)(long)tls_word;
}

static void *take_turn(void *arg)
{
	(void)arg;
	pthread_mutex_lock(&lock);
	while (turn == 0)
		pthread_cond_wait(&changed, &lock);
	turn = 2;
	pthread_cond_signal(&changed);
	pthread_mutex_unlock(&lock);
	return 0;
}

static void *post(void *arg)
{
	(void)arg;
	sem_post(&detached_done);
	return 0;
}

/* Whether the page below the calling thread's stack is unmapped, which
   mprotect cannot change. */
static void *guard_unmapped(void *arg)

{
	(void)arg;
	pthread_attr_t attr;
	void *base;
	size_t size, guard;
	if (pthread_getattr_np(pthread_self(), &attr)
	    || pthread_attr_getstack(&attr, &base, &size)
	    || pthread_attr_getguardsize(&attr, &guard) || guard < 4096)
		return 0;
	int unmapped = mprotect((char *)base - 4096, 4096, PROT_READ) == -1;
	return (void *)(long)(unmapped && mprotect(base, 4096, PROT_READ | PROT_WRITE) == 0);
}

static void *nothing(void *arg)
{
	return arg;
}

/* Touches `depth` bytes of the calling thread's stack, in pages, and gives
   back the address of the lowest. */
static void *touch_stack(void *arg)
{
	size_t depth = (size_t)arg;
	volatile char *frame = __builtin_alloca(depth);
	for (size_t i = 0; i < depth; i += 4096)
		frame[i] = 1;
	frame[depth - 1] = 1;
	return (void *)(long)(frame[0] + frame[depth - 1]);
}

/* The default stack of a thread is 8 MiB, of which one that is created
   without attributes can use a few; the size that is set is rounded up to
   whole pages, a size that is too small or cannot be rounded is refused,
   and a stack of the size that was set can be used. */
static int stack_sizes(void)

{
	pthread_attr_t attr;
	size_t size;
	if (pthread_attr_init(&attr) || pthread_attr_getstacksize(&attr, &size)
	    || size != (size_t)8 << 20)
		return 0;
	pthread_t t;
	void *ret;

	if (pthread_create(&t, 0, touch_stack, (void *)(size_t)(4 << 20))
	    || pthread_join(t, &ret) || ret != (void *)2)
		return 0;
	if (pthread_attr_setstacksize(&attr, 8193) || pthread_attr_getstacksize(&attr, &size)
	    || size != 12288)
		return 0;
	if (pthread_attr_setstacksize(&attr, 16384) || pthread_attr_getstacksize(&attr, &size)
	    || size != 16384)

		return 0;
	if (pthread_attr_setstacksize(&attr, 0) != EINVAL
	    || pthread_attr_setstacksize(&attr, PTHREAD_STACK_MIN - 1) != EINVAL
	    || pthread_attr_setstacksize(&attr, SIZE_MAX) != EINVAL
	    || pthread_attr_setstacksize(&attr, SIZE_MAX - 100) != EINVAL)
		return 0;
	/* A failed call leaves the size as it was. */
	if (pthread_attr_getstacksize(&attr, &size) || size != 16384)

		return 0;
	/* A stack that was set is used. */
	pthread_attr_setstacksize(&attr, 1 << 20);
	if (pthread_create(&t, &attr, touch_stack, (void *)(size_t)(512 << 10))
	    || pthread_join(t, &ret) || ret != (void *)2)
		return 0;
	return 1;
}

/* Threads have their own thread-local storage and share a mutex, hand
   over through a condition variable, end detached, and are created and
   joined many times. */
/* The processor count and the affinity of threads: the count is the
   kernel's whatever a thread is restricted to; sched_setaffinity and
   sched_getaffinity act on the calling thread for pid 0 and on the main
   thread for the process ID, and fail with ESRCH for any other; the
   pthread versions work for the main thread and for a thread that
   pthread_create made, until it is joined; a mask that selects no
   processor and a buffer that is too small are EINVAL. */
/* Says on standard error which check of the affinity test failed. */
static int affinity_failed(int line, int err)

{
	fprintf(stderr, "hello: the affinity check at line %d failed, errno %d\n", line, err);
	return 0;
}

static pthread_t main_thread;
static volatile int affinity_ok;

static int one_cpu_only(const cpu_set_t *set)
{
	return CPU_COUNT(set) == 1 && CPU_ISSET(0, set);
}

static void *affinity_worker(void *arg)
{
	(void)arg;
	cpu_set_t want, got;
	CPU_ZERO(&want);
	CPU_SET(0, &want);
	/* The main thread, by the process ID, and by its pthread. */
	if (sched_setaffinity(getpid(), sizeof want, &want)) {
		affinity_failed(__LINE__, errno);
		return 0;
	}

	if (pthread_getaffinity_np(main_thread, sizeof got, &got) || !one_cpu_only(&got)) {
		affinity_failed(__LINE__, errno);
		return 0;
	}
	/* A thread ID that is not the process's. */
	if (sched_getaffinity(getpid() + 1000, sizeof got, &got) != -1 || errno != ESRCH) {
		affinity_failed(__LINE__, errno);
		return 0;
	}
	affinity_ok = 1;
	return 0;
}

static int affinity_run(void)
{
	uint32_t cpus = 0;
	if (mikros_system_get_cpu_count(&cpus) != 0 || cpus < 1)
		return affinity_failed(__LINE__, errno);
	if (sysconf(_SC_NPROCESSORS_CONF) != (long)cpus
	    || sysconf(_SC_NPROCESSORS_ONLN) != (long)cpus
	    || get_nprocs() != (int)cpus || get_nprocs_conf() != (int)cpus)

		return affinity_failed(__LINE__, errno);
	main_thread = pthread_self();
	cpu_set_t all, got, want;
	CPU_ZERO(&all);
	/* A thread that never had its affinity set is allowed everywhere. */
	if (sched_getaffinity(0, sizeof all, &all) || CPU_COUNT(&all) != (int)cpus)
		return affinity_failed(__LINE__, errno);

	CPU_ZERO(&want);
	CPU_SET(0, &want);
	if (sched_setaffinity(0, sizeof want, &want) || sched_getaffinity(0, sizeof got, &got)
	    || !one_cpu_only(&got))
		return affinity_failed(__LINE__, errno);
	/* The count does not follow the affinity. */
	if (sysconf(_SC_NPROCESSORS_ONLN) != (long)cpus)

		return affinity_failed(__LINE__, errno);
	if (pthread_getaffinity_np(pthread_self(), sizeof got, &got) || !one_cpu_only(&got))
		return affinity_failed(__LINE__, errno);
	/* A mask that selects no processor, a buffer that is too small. */
	cpu_set_t none;
	CPU_ZERO(&none);
	if (sched_setaffinity(0, sizeof none, &none) != -1 || errno != EINVAL)
		return affinity_failed(__LINE__, errno);

	if (cpus > 8 && (sched_getaffinity(0, 1, &got) != -1 || errno != EINVAL))
		return affinity_failed(__LINE__, errno);
	if (pthread_setaffinity_np(pthread_self(), sizeof none, &none) != EINVAL)
		return affinity_failed(__LINE__, errno);
	if (sched_getaffinity(getpid() + 1000, sizeof got, &got) != -1 || errno != ESRCH)
		return affinity_failed(__LINE__, errno);

	/* Another thread restricts the main thread and its own. */
	pthread_t w;
	if (pthread_create(&w, 0, affinity_worker, 0))
		return affinity_failed(__LINE__, errno);
	cpu_set_t everywhere;
	CPU_ZERO(&everywhere);
	for (uint32_t i = 0; i < cpus && i < CPU_SETSIZE; i++)
		CPU_SET(i, &everywhere);

	/* The worker, which can be read while it lives or after it ended
	   and before it is joined. */
	for (int tries = 0; tries < 1000 && !affinity_ok; tries++)
		usleep(1000);
	if (pthread_getaffinity_np(w, sizeof got, &got) != 0 && !affinity_ok)
		return affinity_failed(__LINE__, errno);
	if (pthread_setaffinity_np(w, sizeof everywhere, &everywhere) != 0)
		return affinity_failed(__LINE__, errno);

	if (pthread_join(w, 0) || !affinity_ok)
		return affinity_failed(__LINE__, errno);
	/* The main thread, restricted by the worker, is restored. */
	if (sched_setaffinity(0, sizeof everywhere, &everywhere)
	    || sched_getaffinity(0, sizeof got, &got) || CPU_COUNT(&got) != (int)cpus)
		return affinity_failed(__LINE__, errno);
	return 1;
}

static int threads_run(void)
{
	pthread_t t[4];
	for (long i = 0; i < 4; i++)
		if (pthread_create(&t[i], 0, count, (void *)(i + 10)))
			return 0;
	for (long i = 0; i < 4; i++) {
		void *ret;
		if (pthread_join(t[i], &ret) || ret != (void *)(i + 10))
			return 0;
	}
	if (counter != 40000 || tls_word != 5)

		return 0;
	pthread_t waiter;
	if (pthread_create(&waiter, 0, take_turn, 0))
		return 0;
	pthread_mutex_lock(&lock);
	turn = 1;
	pthread_cond_signal(&changed);
	while (turn != 2)
		pthread_cond_wait(&changed, &lock);
	pthread_mutex_unlock(&lock);
	if (pthread_join(waiter, 0))
		return 0;

	pthread_attr_t detached;
	pthread_attr_init(&detached);
	pthread_attr_setdetachstate(&detached, PTHREAD_CREATE_DETACHED);
	sem_init(&detached_done, 0, 0);

	for (int i = 0; i < 20; i++) {
		pthread_t d;
		if (pthread_create(&d, &detached, post, 0) || sem_wait(&detached_done))
			return 0;
	}
	pthread_t g;
	void *unmapped;
	if (pthread_create(&g, 0, guard_unmapped, 0) || pthread_join(g, &unmapped)
	    || !unmapped)

		return 0;
	if (!stack_sizes())
		return 0;
	for (long i = 0; i < 200; i++) {
		pthread_t n;
		void *ret;
		if (pthread_create(&n, 0, nothing, (void *)i) || pthread_join(n, &ret)
		    || ret != (void *)i)
			return 0;
	}
	return 1;
}

static volatile sig_atomic_t caught, caught_code;
static void *volatile caught_at;
static char *volatile altstack_base;
static volatile int on_altstack;
static sigjmp_buf fault_return;

static void on_signal(int signo, siginfo_t *info, void *context)
{
	(void)context;
	caught = signo;
	caught_code = info->si_code;
}

static void on_altstack_signal(int signo)
{
	char here;
	(void)signo;
	on_altstack = &here >= altstack_base && &here < altstack_base + 65536;
}

static void on_fault(int signo, siginfo_t *info, void *context)
{
	(void)context;
	caught = signo;
	caught_code = info->si_code;
	caught_at = info->si_addr;
	siglongjmp(fault_return, 1);
}

/* A handler that also blocks SIGUSR2 for the code it returns to. */
static void on_signal_blocking(int signo, siginfo_t *info, void *context)
{
	(void)info;
	caught = signo;
	sigaddset(&((ucontext_t *)context)->uc_sigmask, SIGUSR2);
}

static sem_t waiter_ready;

/* Waits for SIGUSR1, which it blocks, after saying it is ready: a new
   thread starts with no signals blocked until musl restores the mask it
   inherits. */
static void *wait_for_usr1(void *arg)

{
	(void)arg;
	sem_post(&waiter_ready);
	sigset_t set;
	sigemptyset(&set);
	sigaddset(&set, SIGUSR1);
	struct timespec timeout = { 5, 0 };
	siginfo_t info;
	int signo = sigtimedwait(&set, &info, &timeout);
	return (void *)(long)(signo == SIGUSR1 && info.si_code == SI_TKILL);
}

/* Handlers run with Linux's siginfo_t and ucontext_t, on the alternate
   stack when asked, for blocked signals once they are unblocked, and for
   faults; threads are signalled and wait for signals. */
static int signals_are_handled(void)

{
	struct sigaction sa = { 0 }, old;
	sa.sa_sigaction = on_signal;
	sa.sa_flags = SA_SIGINFO;
	if (sigaction(SIGUSR1, &sa, 0) || raise(SIGUSR1) || caught != SIGUSR1
	    || caught_code != SI_TKILL)
		return 0;

	if (sigaction(SIGUSR1, 0, &old) || old.sa_sigaction != on_signal
	    || !(old.sa_flags & SA_SIGINFO))
		return 0;
	sigset_t usr2, pending, mask;
	sigemptyset(&usr2);
	sigaddset(&usr2, SIGUSR2);
	caught = 0;

	if (sigaction(SIGUSR2, &sa, 0) || sigprocmask(SIG_BLOCK, &usr2, 0)
	    || raise(SIGUSR2) || caught != 0 || sigpending(&pending)
	    || !sigismember(&pending, SIGUSR2)
	    || sigprocmask(SIG_UNBLOCK, &usr2, 0) || caught != SIGUSR2)
		return 0;
	sa.sa_sigaction = on_signal_blocking;
	if (sigaction(SIGUSR1, &sa, 0) || raise(SIGUSR1)
	    || sigprocmask(SIG_BLOCK, 0, &mask) || !sigismember(&mask, SIGUSR2)
	    || sigprocmask(SIG_UNBLOCK, &usr2, 0))

		return 0;
	stack_t ss = { .ss_sp = malloc(65536), .ss_size = 65536 }, small = ss, got;
	small.ss_size = 8192;
	altstack_base = ss.ss_sp;
	struct sigaction alt = { 0 };
	alt.sa_handler = on_altstack_signal;
	alt.sa_flags = SA_ONSTACK;

	if (!ss.ss_sp || sigaltstack(&small, 0) != -1 || errno != ENOMEM
	    || sigaltstack(&ss, 0) || sigaltstack(0, &got) || got.ss_sp != ss.ss_sp
	    || got.ss_flags != 0 || sigaction(SIGUSR2, &alt, 0) || raise(SIGUSR2)
	    || !on_altstack)
		return 0;
	struct sigaction fault = { 0 };
	fault.sa_sigaction = on_fault;

	fault.sa_flags = SA_SIGINFO;
	caught = 0;
	if (sigaction(SIGSEGV, &fault, 0))
		return 0;
	if (sigsetjmp(fault_return, 1) == 0)
		*(volatile int *)16 = 1;
	if (caught != SIGSEGV || caught_code != SEGV_MAPERR || caught_at != (void *)16)
		return 0;

	/* The waiter starts with SIGUSR1 blocked, so the signal waits for
	   it. */
	pthread_t waiter;
	void *woke;
	sigset_t usr1;
	sigemptyset(&usr1);
	sigaddset(&usr1, SIGUSR1);
	sem_init(&waiter_ready, 0, 0);

	if (sigprocmask(SIG_BLOCK, &usr1, 0)
	    || pthread_create(&waiter, 0, wait_for_usr1, 0)
	    || sigprocmask(SIG_UNBLOCK, &usr1, 0) || sem_wait(&waiter_ready)
	    || pthread_kill(waiter, SIGUSR1) || pthread_join(waiter, &woke) || !woke)
		return 0;
	struct timespec none = { 0, 1000000 };
	signal(SIGUSR1, SIG_IGN);
	return raise(SIGUSR1) == 0 && sigtimedwait(&usr2, 0, &none) == -1
		&& signal(SIGUSR1, SIG_DFL) == SIG_IGN;
}

/* Blocked signals stay pending until they are waited for, threads are
   signalled, and alternate stacks are set and reported. */
static int signals_wait(void)

{
	sigset_t usr2, pending, mask;
	sigemptyset(&usr2);
	sigaddset(&usr2, SIGUSR2);
	siginfo_t info;
	struct timespec none = { 0, 1000000 };

	if (sigprocmask(SIG_BLOCK, &usr2, 0) || raise(SIGUSR2) || sigpending(&pending)
	    || !sigismember(&pending, SIGUSR2) || sigprocmask(SIG_BLOCK, 0, &mask)
	    || !sigismember(&mask, SIGUSR2)
	    || sigtimedwait(&usr2, &info, &none) != SIGUSR2 || info.si_code != SI_TKILL
	    || sigtimedwait(&usr2, 0, &none) != -1 || errno != EAGAIN || sigpending(&pending)
	    || sigismember(&pending, SIGUSR2) || sigprocmask(SIG_UNBLOCK, &usr2, 0))
		return 0;
	stack_t ss = { .ss_sp = malloc(65536), .ss_size = 65536 }, small = ss, got;
	small.ss_size = 8192;

	if (!ss.ss_sp || sigaltstack(&small, 0) != -1 || errno != ENOMEM
	    || sigaltstack(&ss, 0) || sigaltstack(0, &got) || got.ss_sp != ss.ss_sp
	    || got.ss_size != 65536 || got.ss_flags != 0)
		return 0;
	/* The waiter starts with SIGUSR1 blocked, so the signal waits for
	   it. */
	pthread_t waiter;
	void *woke;
	sigset_t usr1;

	sigemptyset(&usr1);
	sigaddset(&usr1, SIGUSR1);
	sem_init(&waiter_ready, 0, 0);
	return sigprocmask(SIG_BLOCK, &usr1, 0) == 0
		&& pthread_create(&waiter, 0, wait_for_usr1, 0) == 0
		&& sigprocmask(SIG_UNBLOCK, &usr1, 0) == 0 && sem_wait(&waiter_ready) == 0
		&& pthread_kill(waiter, SIGUSR1) == 0 && pthread_join(waiter, &woke) == 0
		&& woke && gettid() > 0;
}

/* A pipe carries what is written to its other end, ends once the
   writing end is closed, and keeps FD_CLOEXEC. */
static int pipes_carry_data(void)

{
	int p[2], q[2];
	char buf[8];
	struct stat st;
	if (pipe(p) || write(p[1], "abc", 3) != 3 || read(p[0], buf, sizeof buf) != 3
	    || memcmp(buf, "abc", 3) != 0 || fstat(p[0], &st) || !S_ISFIFO(st.st_mode)
	    || close(p[1]) || read(p[0], buf, sizeof buf) != 0 || close(p[0]))

		return 0;
	int ok = pipe2(q, O_CLOEXEC) == 0 && fcntl(q[0], F_GETFD) == FD_CLOEXEC
		&& fcntl(q[1], F_GETFD) == FD_CLOEXEC;
	close(q[0]);
	close(q[1]);
	return ok;
}

/* poll reports a pipe's ends as they become ready, waits for its
   timeout, reports closed descriptors and finds files always ready. */
static int pipes_are_polled(void)

{
	int p[2];
	char c;
	struct timespec before, after;
	if (pipe(p))
		return 0;

	struct pollfd fds[2] = {{.fd = p[0], .events = POLLIN}, {.fd = p[1], .events = POLLOUT}};
	int ok = poll(fds, 1, 0) == 0 && fds[0].revents == 0;
	clock_gettime(CLOCK_MONOTONIC, &before);
	ok = ok && poll(fds, 1, 20) == 0;
	clock_gettime(CLOCK_MONOTONIC, &after);
	ok = ok && ns(after) - ns(before) >= 20000000;
	ok = ok && poll(fds, 2, -1) == 1 && fds[0].revents == 0 && fds[1].revents == POLLOUT;

	ok = ok && write(p[1], "x", 1) == 1 && poll(fds, 2, -1) == 2 && fds[0].revents == POLLIN
		&& fds[1].revents == POLLOUT;
	ok = ok && read(p[0], &c, 1) == 1 && close(p[1]) == 0;
	ok = ok && poll(fds, 2, -1) == 2 && (fds[0].revents & POLLHUP) && fds[1].revents == POLLNVAL;
	close(p[0]);
	int file = open(GREETING, O_RDONLY);

	struct pollfd f = {.fd = file, .events = POLLIN | POLLOUT};
	ok = ok && file >= 0 && poll(&f, 1, -1) == 1 && f.revents == (POLLIN | POLLOUT);
	struct pollfd none = {.fd = -1, .events = POLLIN};
	ok = ok && poll(&none, 1, 0) == 0 && none.revents == 0;
	close(file);
	return ok;
}

/* /dev holds only null, zero, random and urandom: null reads nothing
   and takes every write, and nothing can be created there. */
static int dev_files_work(void)

{
	char buf[8];
	struct stat st;
	int fd = open("/dev/null", O_RDWR);
	int ok = fd >= 0 && write(fd, "discarded", 9) == 9 && read(fd, buf, sizeof buf) == 0
		&& fstat(fd, &st) == 0 && (st.st_mode & 0777) == 0666;
	close(fd);
	fd = open("/dev/null", O_WRONLY | O_CREAT | O_TRUNC, 0644);
	ok = ok && fd >= 0 && write(fd, "x", 1) == 1;
	close(fd);
	ok = ok && open("/dev/other", O_WRONLY | O_CREAT, 0644) == -1 && errno == EROFS;

	ok = ok && open("/dev/other", O_RDONLY) == -1 && errno == ENOENT;
	/* zero reads as zero bytes, and random and urandom give as many
	   bytes as asked for; writes to them are discarded. */
	char zeros[64], noise[64];
	memset(zeros, 1, sizeof zeros);
	fd = open("/dev/zero", O_RDWR);
	ok = ok && fd >= 0 && read(fd, zeros, sizeof zeros) == sizeof zeros
		&& write(fd, "x", 1) == 1;
	close(fd);
	for (size_t i = 0; i < sizeof zeros; i++)
		ok = ok && zeros[i] == 0;
	const char *random_files[] = {"/dev/random", "/dev/urandom"};

	for (int i = 0; i < 2; i++) {
		memset(noise, 0, sizeof noise);
		fd = open(random_files[i], O_RDWR);
		ok = ok && fd >= 0 && read(fd, noise, sizeof noise) == sizeof noise
			&& write(fd, "x", 1) == 1 && memcmp(noise, zeros, sizeof noise) != 0;
		close(fd);
	}
	const char *names[] = {"null", "zero", "random", "urandom"};
	int found[4] = {0}, others = 0;
	DIR *dev = opendir("/dev");
	struct dirent *e;

	while (dev && (e = readdir(dev))) {
		int known = 0;
		for (int i = 0; i < 4; i++)
			if (strcmp(e->d_name, names[i]) == 0) {
				found[i]++;
				known = 1;
			}
		if (!known && strcmp(e->d_name, ".") && strcmp(e->d_name, ".."))
			others++;
	}

	if (dev)
		closedir(dev);
	for (int i = 0; i < 4; i++)
		ok = ok && found[i] == 1;
	return ok && others == 0;
}

static void on_wake(int signo)
{
	(void)signo;
}

/* Set once the wait that wake_main interrupts has ended. */
static atomic_int waited;

/* Sends SIGUSR2 to the thread `arg` every 5 ms until its wait has ended:
   a signal that comes before the wait begins, as on a slow machine, is
   handled without ending it. The caller clears `waited` before it
   starts the thread and sets it once the wait ended. */
static void *wake_main(void *arg)

{
	struct timespec t = {0, 5000000};
	while (!atomic_load(&waited)) {
		nanosleep(&t, 0);
		pthread_kill(*(pthread_t *)arg, SIGUSR2);
	}
	return 0;
}

/* nanosleep and clock_nanosleep sleep for a time or until a deadline,
   refuse an invalid time and a clock they cannot sleep on, and a signal
   ends a sleep early with EINTR and the time that was left. */
static int sleeps_end_in_time(void)

{
	struct timespec before, after, t = {0, 10000000};
	clock_gettime(CLOCK_MONOTONIC, &before);
	int ok = nanosleep(&t, 0) == 0;
	clock_gettime(CLOCK_MONOTONIC, &after);
	ok = ok && ns(after) - ns(before) >= 10000000;

	struct timespec until = {after.tv_sec + (after.tv_nsec >= 990000000),
		(after.tv_nsec + 10000000) % 1000000000};
	ok = ok && clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &until, 0) == 0;
	clock_gettime(CLOCK_MONOTONIC, &after);
	ok = ok && ns(after) >= ns(until);
	struct timespec bad = {0, 1000000000};
	ok = ok && nanosleep(&bad, 0) == -1 && errno == EINVAL;
	ok = ok && clock_nanosleep(CLOCK_PROCESS_CPUTIME_ID, 0, &t, 0) == EINVAL;

	struct sigaction sa = {.sa_handler = on_wake}, old;
	sigaction(SIGUSR2, &sa, &old);
	pthread_t self = pthread_self(), waker;
	struct timespec second = {1, 0}, left = {0, 0};
	atomic_store(&waited, 0);
	if (pthread_create(&waker, 0, wake_main, &self))
		return 0;

	int r = nanosleep(&second, &left);
	int e = errno;
	atomic_store(&waited, 1);
	pthread_join(waker, 0);
	sigaction(SIGUSR2, &old, 0);
	return ok && r == -1 && e == EINTR && left.tv_sec == 0 && left.tv_nsec > 0;
}

/* The process manager keeps each process's group and session: setsid
   makes the caller lead a new session and group, a group leader cannot
   start another, setpgid moves the caller only to a group of its
   session, kill(0) signals the caller's group, and kill(-1) the
   processes it may signal. */
static int groups_and_sessions(void)

{
	pid_t me = getpid();
	int ok = getpgrp() == getpgid(0) && getpgid(me) == getpgid(0) && getsid(0) == getsid(me);
	ok = ok && getpgid(99999) == -1 && errno == ESRCH;
	ok = ok && setsid() == me && getsid(0) == me && getpgrp() == me;
	ok = ok && setsid() == -1 && errno == EPERM;
	ok = ok && setpgid(0, 0) == 0 && getpgrp() == me;
	ok = ok && setpgid(0, 99999) == -1 && errno == EPERM;
	/* Other processes run, so kill(-1) finds some; run as an app, it may
	   signal none of them. */
	return ok && kill(0, 0) == 0 && (kill(-1, 0) == 0 || errno == EPERM);
}

/* waitpid reports a child's stop with WUNTRACED and its continuation
   with WCONTINUED, each once, before its end. */
static int stops_are_reported(void)

{
	char *args[] = {"/system/bin/probe", "sleep", 0};
	pid_t pid;
	int status = 0;
	if (posix_spawn(&pid, args[0], 0, 0, args, environ))
		return 0;
	int ok = kill(pid, SIGSTOP) == 0 && waitpid(pid, &status, WUNTRACED) == pid
		&& WIFSTOPPED(status) && WSTOPSIG(status) == SIGSTOP;

	ok = ok && waitpid(pid, &status, WUNTRACED | WNOHANG) == 0;
	ok = ok && kill(pid, SIGCONT) == 0 && waitpid(pid, &status, WCONTINUED) == pid
		&& WIFCONTINUED(status);
	kill(pid, SIGKILL);
	return ok && waitpid(pid, &status, 0) == pid && WIFSIGNALED(status)
		&& WTERMSIG(status) == SIGKILL;
}

/* select reports a pipe's ends as they become ready and keeps only the
   ready descriptors in its sets, waits for its timeout, and refuses a
   closed descriptor; pselect and ppoll do the same with a timespec. */
static int pipes_are_selected(void)

{
	int p[2];
	if (pipe(p))
		return 0;
	fd_set r, w;
	struct timeval none = {0, 0}, short_wait = {0, 20000};
	struct timespec before, after;

	FD_ZERO(&r);
	FD_ZERO(&w);
	FD_SET(p[0], &r);
	FD_SET(p[1], &w);
	int ok = select(p[1] + 1, &r, &w, 0, &none) == 1 && !FD_ISSET(p[0], &r) && FD_ISSET(p[1], &w);
	FD_ZERO(&r);
	FD_SET(p[0], &r);
	clock_gettime(CLOCK_MONOTONIC, &before);

	ok = ok && select(p[0] + 1, &r, 0, 0, &short_wait) == 0;
	clock_gettime(CLOCK_MONOTONIC, &after);
	ok = ok && ns(after) - ns(before) >= 20000000;
	ok = ok && write(p[1], "x", 1) == 1;
	FD_ZERO(&r);
	FD_SET(p[0], &r);
	struct timespec ts = {1, 0};
	ok = ok && pselect(p[0] + 1, &r, 0, 0, &ts, 0) == 1 && FD_ISSET(p[0], &r);

	struct pollfd f = {.fd = p[0], .events = POLLIN};
	ok = ok && ppoll(&f, 1, &ts, 0) == 1 && f.revents == POLLIN;
	close(p[0]);
	close(p[1]);
	FD_ZERO(&r);
	FD_SET(p[0], &r);
	return ok && select(p[0] + 1, &r, 0, 0, &none) == -1 && errno == EBADF;
}

static volatile sig_atomic_t woken;

static void on_usr2(int signo)
{
	(void)signo;
	woken++;
}

/* sigsuspend, ppoll and pselect wait with their mask in one step: a
   signal that the mask lets in ends the wait with EINTR even when it was
   pending before, its handler runs, and the old mask, which blocks it,
   is back afterwards. pause ends with EINTR after a handler runs, also
   when its action asks for interrupted calls to restart. */
static int masks_apply_to_waits(void)

{
	struct sigaction sa = {.sa_handler = on_usr2}, old;
	sigset_t usr2, before, now, empty;
	sigemptyset(&usr2);
	sigaddset(&usr2, SIGUSR2);
	sigemptyset(&empty);
	sigaction(SIGUSR2, &sa, &old);
	sigprocmask(SIG_BLOCK, &usr2, &before);
	woken = 0;

	raise(SIGUSR2);
	int ok = woken == 0 && sigsuspend(&empty) == -1 && errno == EINTR && woken == 1;
	sigprocmask(SIG_BLOCK, 0, &now);
	ok = ok && sigismember(&now, SIGUSR2);
	struct timespec second = {1, 0};
	struct pollfd none = {.fd = -1};
	raise(SIGUSR2);
	ok = ok && ppoll(&none, 1, &second, &empty) == -1 && errno == EINTR && woken == 2;
	raise(SIGUSR2);

	ok = ok && pselect(0, 0, 0, 0, &second, &empty) == -1 && errno == EINTR && woken == 3;
	sigprocmask(SIG_SETMASK, &before, 0);
	sa.sa_flags = SA_RESTART;
	sigaction(SIGUSR2, &sa, 0);
	pthread_t self = pthread_self(), waker;
	atomic_store(&waited, 0);
	if (pthread_create(&waker, 0, wake_main, &self))
		return 0;
	int r = pause();

	int e = errno;
	atomic_store(&waited, 1);
	pthread_join(waker, 0);
	/* A signal sent again before the waker saw the wait end may have run
	   the handler once more. */
	ok = ok && r == -1 && e == EINTR && woken >= 4;
	sigaction(SIGUSR2, &old, 0);
	return ok;
}

static volatile sig_atomic_t piped;

static void on_pipe(int signo)
{
	piped = signo;
}

/* kill sends to a process ID through the process manager, before it
   returns when the process is the caller, and a write to a pipe whose
   reading end is closed raises SIGPIPE and fails. */
static int processes_are_signalled(void)

{
	struct sigaction sa = { 0 };
	sa.sa_sigaction = on_signal;
	sa.sa_flags = SA_SIGINFO;
	caught = 0;
	if (getpid() <= 0 || getppid() <= 0 || sigaction(SIGUSR1, &sa, 0)
	    || kill(getpid(), 0) || kill(getpid(), SIGUSR1) || caught != SIGUSR1
	    || caught_code != SI_USER || kill(999999, 0) != -1 || errno != ESRCH
	    || kill(getpid(), 65) != -1 || errno != EINVAL)
		return 0;

	signal(SIGUSR1, SIG_DFL);
	int p[2];
	if (pipe(p) || close(p[0]) || signal(SIGPIPE, on_pipe) == SIG_ERR)
		return 0;
	int ok = write(p[1], "x", 1) == -1 && errno == EPIPE && piped == SIGPIPE;
	signal(SIGPIPE, SIG_IGN);
	piped = 0;
	ok = ok && write(p[1], "x", 1) == -1 && errno == EPIPE && piped == 0;
	close(p[1]);
	return ok;
}

/* A process without children has none to wait for, and cannot fork. */
static int no_children_to_wait_for(void)
{
	int status;
	return waitpid(-1, &status, WNOHANG) == -1 && errno == ECHILD
		&& wait(&status) == -1 && errno == ECHILD
		&& waitpid(-1, &status, 1 << 20) == -1 && errno == EINVAL
		&& fork() == -1 && errno == ENOSYS;
}

/* Starts spawn-child, which checks what it was given and exits with 7,
   with its output to a pipe, a file opened for it as descriptor 5 and a
   descriptor 6 that closes on exec, and waits for it. spawn-child stays
   until descriptor 8 reaches its end, and is not reported ended before.
   With `exec`, spawn-child first replaces itself with execve. */
static int spawn_and_wait(int search, int exec)

{
	int p[2], hold[2];
	if (pipe(p) || dup3(p[0], 6, O_CLOEXEC) != 6 || pipe2(hold, O_CLOEXEC))
		return 0;
	posix_spawn_file_actions_t fa;
	posix_spawn_file_actions_init(&fa);
	/* The actions run in order: descriptor 5 may be one of the pipes'
	   ends, as when this program starts with 0, 1 and 2 open, so the
	   ends are moved before the greeting is opened there. */
	posix_spawn_file_actions_adddup2(&fa, p[1], 1);
	posix_spawn_file_actions_adddup2(&fa, hold[0], 8);

	posix_spawn_file_actions_addclose(&fa, p[0]);
	posix_spawn_file_actions_addopen(&fa, 5, GREETING, O_RDONLY, 0);
	char *args[] = { "spawn-child", "one", "two", 0 };
	char *exec_args[] = { "spawn-child", "exec", 0 };
	char *env[] = { "SPAWN_TEST=yes", 0 };
	pid_t pid;
	int r = search ? posix_spawnp(&pid, "spawn-child", &fa, 0, args, env)
		       : posix_spawn(&pid, "/system/bin/spawn-child", &fa, 0,
				     exec ? exec_args : args, env);
	posix_spawn_file_actions_destroy(&fa);
	close(p[1]);
	close(6);

	close(hold[0]);
	char buf[64];
	size_t got = 0;
	ssize_t n;
	while (r == 0 && got < 13 && (n = read(p[0], buf + got, sizeof buf - got)) > 0)
		got += n;
	int status;
	int running = r == 0 && waitpid(pid, &status, WNOHANG) == 0;
	close(hold[1]);
	while (r == 0 && (n = read(p[0], buf + got, sizeof buf - got)) > 0)
		got += n;
	close(p[0]);

	status = -1;
	pid_t waited = r == 0 ? waitpid(pid, &status, 0) : -1;
	int ok = r == 0 && running && pid > 0 && got == 13
		&& memcmp(buf, "child output\n", 13) == 0 && waited == pid
		&& WIFEXITED(status) && WEXITSTATUS(status) == 7
		&& waitpid(pid, &status, 0) == -1 && errno == ECHILD;
	if (!ok)
		fprintf(stderr, "spawn_and_wait(%d, %d): spawn %d, running %d, read %zu, "
			"waited %d for %d, status %#x\n", search, exec, r, running, got,
			(int)waited, (int)pid, status);
	return ok;
}

/* Programs are started by path and by search, and replace themselves,
   their exit is waited for, and what cannot be done fails as it
   should. */
static int programs_are_spawned(void)

{
	char *args[] = { "missing", 0 };
	pid_t pid;
	int status;
	posix_spawnattr_t attr;
	posix_spawnattr_init(&attr);
	sigset_t usr1;

	sigemptyset(&usr1);
	sigaddset(&usr1, SIGUSR1);
	posix_spawnattr_setsigmask(&attr, &usr1);
	posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETSIGMASK);
	int masked = posix_spawn(&pid, "/system/bin/spawn-child", 0, &attr, args, 0);
	posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETPGROUP);
	int grouped = posix_spawn(&pid, "/system/bin/spawn-child", 0, &attr, args, 0);

	const char *failed = !spawn_and_wait(0, 0) ? "spawning by path"
		: !spawn_and_wait(0, 1) ? "spawning a program that replaces itself"
		: setenv("PATH", "/nowhere:/system/bin", 1) != 0 || !spawn_and_wait(1, 0)
			? "spawning by search"
		: posix_spawn(&pid, "/system/bin/missing", 0, 0, args, 0) != ENOENT
			? "refusing a missing program"
		: posix_spawnp(&pid, "missing", 0, 0, args, 0) != ENOENT
			? "refusing a missing program by search"
		: masked != ENOSYS || grouped != ENOSYS ? "refusing attributes"
		: waitpid(-1, &status, WNOHANG) != -1 || errno != ECHILD
			? "having no child left"
		: 0;

	if (failed)
		fprintf(stderr, "programs_are_spawned: %s failed\n", failed);
	return !failed;
}

/* Scripts run through the interpreter that their first line names, with
   its argument and the script's path; a file that is no program, and a
   script whose interpreter is one, are not executables, and a missing
   interpreter is missing. */
static int scripts_are_run(void)

{
	pid_t pid;
	int status;
	char *args[] = { "spawn-script", "a", 0 };
	char *other[] = { "x", 0 };
	const char *failed =
		posix_spawn(&pid, "/system/bin/spawn-script", 0, 0, args, 0) != 0
			? "spawning a script"
		: waitpid(pid, &status, 0) != pid || !WIFEXITED(status)

				|| WEXITSTATUS(status) != 9
			? "running its interpreter"
		: posix_spawn(&pid, "/system/bin/not-a-program", 0, 0, other, 0) != ENOEXEC
			? "refusing a file that is no program"
		: posix_spawn(&pid, "/system/bin/script-of-script", 0, 0, other, 0) != ENOEXEC
			? "refusing a script as an interpreter"
		: posix_spawn(&pid, "/system/bin/script-without-interpreter", 0, 0, other, 0)

				!= ENOENT
			? "refusing a missing interpreter"
		: 0;
	if (failed)
		fprintf(stderr, "scripts_are_run: %s failed\n", failed);
	return !failed;
}

/* An epoll instance reports a pipe's ends: a level-triggered entry for
   as long as it is ready, an edge-triggered one once per change, and a
   closed peer as a hang-up. An entry goes with its description. It
   refuses what it cannot watch, a signal ends its waits, also through
   epoll_pwait's mask, and a spawned program does not get it. */
static int epolls_report_streams(void)

{
	int p[2];
	char c;
	struct epoll_event ev = {.events = EPOLLIN, .data.u64 = 1}, got[4];
	int ep = epoll_create1(EPOLL_CLOEXEC);
	if (ep < 0 || pipe(p))
		return 0;

	int ok = (fcntl(ep, F_GETFD) & FD_CLOEXEC) && epoll_ctl(ep, EPOLL_CTL_ADD, p[0], &ev) == 0
		&& epoll_ctl(ep, EPOLL_CTL_ADD, p[0], &ev) == -1 && errno == EEXIST
		&& epoll_wait(ep, got, 4, 0) == 0 && write(p[1], "ab", 2) == 2
		&& epoll_wait(ep, got, 4, -1) == 1 && got[0].events == EPOLLIN && got[0].data.u64 == 1
		&& epoll_wait(ep, got, 4, 0) == 1 && read(p[0], &c, 1) == 1
		&& epoll_wait(ep, got, 4, 0) == 1 && read(p[0], &c, 1) == 1
		&& epoll_wait(ep, got, 4, 0) == 0;
	ev = (struct epoll_event){.events = EPOLLIN | EPOLLET, .data.u64 = 2};
	ok = ok && epoll_ctl(ep, EPOLL_CTL_MOD, p[0], &ev) == 0 && write(p[1], "c", 1) == 1
		&& epoll_wait(ep, got, 4, 0) == 1 && got[0].data.u64 == 2 && epoll_wait(ep, got, 4, 0) == 0
		&& read(p[0], &c, 1) == 1;

	ev = (struct epoll_event){.events = EPOLLOUT, .data.u64 = 3};
	ok = ok && epoll_ctl(ep, EPOLL_CTL_ADD, p[1], &ev) == 0 && epoll_wait(ep, got, 4, 0) == 1
		&& got[0].events == EPOLLOUT && got[0].data.u64 == 3
		&& epoll_ctl(ep, EPOLL_CTL_DEL, p[1], 0) == 0
		&& epoll_ctl(ep, EPOLL_CTL_DEL, p[1], 0) == -1 && errno == ENOENT;
	ev = (struct epoll_event){.events = EPOLLIN | EPOLLRDHUP, .data.u64 = 4};
	ok = ok && epoll_ctl(ep, EPOLL_CTL_MOD, p[0], &ev) == 0 && close(p[1]) == 0
		&& epoll_wait(ep, got, 4, -1) == 1 && got[0].events == (EPOLLHUP | EPOLLRDHUP)

		&& got[0].data.u64 == 4 && close(p[0]) == 0 && epoll_wait(ep, got, 4, 0) == 0;
	int file = open(GREETING, O_RDONLY);
	ev.events = EPOLLIN;
	ok = ok && file >= 0 && epoll_ctl(ep, EPOLL_CTL_ADD, file, &ev) == -1 && errno == EPERM
		&& epoll_ctl(ep, EPOLL_CTL_ADD, ep, &ev) == -1 && errno == EINVAL
		&& epoll_ctl(ep, EPOLL_CTL_ADD, 999, &ev) == -1 && errno == EBADF
		&& epoll_ctl(file, EPOLL_CTL_ADD, ep, &ev) == -1 && errno == EINVAL
		&& epoll_wait(ep, got, 0, 0) == -1 && errno == EINVAL
		&& read(ep, &c, 1) == -1 && errno == EINVAL;

	close(file);
	/* With nothing to report, only a signal ends the waits. */
	struct sigaction sa = {.sa_handler = on_wake}, old;
	sigset_t usr2, before, empty;
	sigemptyset(&usr2);
	sigaddset(&usr2, SIGUSR2);
	sigemptyset(&empty);
	sigaction(SIGUSR2, &sa, &old);
	pthread_t self = pthread_self(), waker;

	for (int masked = 0; masked < 2; masked++) {
		if (masked)
			sigprocmask(SIG_BLOCK, &usr2, &before);
		atomic_store(&waited, 0);
		if (pthread_create(&waker, 0, wake_main, &self))
			return 0;
		int r = masked ? epoll_pwait(ep, got, 4, -1, &empty) : epoll_wait(ep, got, 4, -1);

		int e = errno;
		atomic_store(&waited, 1);
		pthread_join(waker, 0);
		if (masked)
			sigprocmask(SIG_SETMASK, &before, 0);
		ok = ok && r == -1 && e == EINTR;
	}

	sigaction(SIGUSR2, &old, 0);
	char *args[] = { "spawn-child", "closed", "9", 0 };
	pid_t pid;
	int status;
	ok = ok && dup2(ep, 9) == 9
		&& posix_spawn(&pid, "/system/bin/spawn-child", 0, 0, args, 0) == 0
		&& waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 7;
	close(9);
	close(ep);
	return ok;
}

/* A timer descriptor on the monotonic clock, the only clock it takes.
   A read gives the expirations since the last read, waiting for one,
   or failing with EAGAIN with O_NONBLOCK. A periodic timer counts the
   periods that passed unread and is armed again for the next one. poll
   and edge-triggered epoll find the descriptor readable once its timer
   expired. gettime gives the time left and the period, settime the old
   setting. Writes and seeks fail, and a spawned program does not get
   the descriptor. */
static int timerfds_count_expirations(void)

{
	const long ms = 1000000;
	uint64_t n = 0;
	struct itimerspec once = {.it_value = {.tv_nsec = 10 * ms}};
	struct itimerspec every = {.it_interval = {.tv_nsec = 5 * ms}, .it_value = {.tv_nsec = 5 * ms}};
	struct itimerspec got, old, off = {0}, bad = {.it_value = {.tv_nsec = 1000 * ms}};
	struct pollfd pfd;

	int t = timerfd_create(CLOCK_MONOTONIC, TFD_NONBLOCK | TFD_CLOEXEC);
	if (t < 0)
		return 0;
	pfd = (struct pollfd){.fd = t, .events = POLLIN};
	int ok = timerfd_create(CLOCK_REALTIME, 0) == -1 && errno == EINVAL
		&& timerfd_create(CLOCK_MONOTONIC, 1) == -1 && errno == EINVAL
		&& (fcntl(t, F_GETFD) & FD_CLOEXEC) && (fcntl(t, F_GETFL) & O_NONBLOCK)

		/* Disarmed: nothing to read and no time left. */
		&& read(t, &n, 8) == -1 && errno == EAGAIN && read(t, &n, 4) == -1 && errno == EINVAL
		&& timerfd_gettime(t, &got) == 0 && got.it_value.tv_sec == 0 && got.it_value.tv_nsec == 0
		&& poll(&pfd, 1, 0) == 0
		/* Once: one expiration, after which it is disarmed. */
		&& timerfd_settime(t, 0, &once, 0) == 0 && timerfd_gettime(t, &got) == 0
		&& got.it_value.tv_sec == 0 && got.it_value.tv_nsec > 0 && got.it_value.tv_nsec <= 10 * ms
		&& poll(&pfd, 1, -1) == 1 && pfd.revents == POLLIN
		&& read(t, &n, 8) == 8 && n == 1 && read(t, &n, 8) == -1 && errno == EAGAIN
		&& poll(&pfd, 1, 0) == 0;

	/* Periodic, with reads that wait: expirations add up while unread. */
	struct timespec pause = {.tv_nsec = 30 * ms};
	ok = ok && fcntl(t, F_SETFL, 0) == 0 && !(fcntl(t, F_GETFL) & O_NONBLOCK)
		&& timerfd_settime(t, 0, &every, &old) == 0 && old.it_value.tv_nsec == 0
		&& old.it_interval.tv_nsec == 0 && read(t, &n, 8) == 8 && n >= 1
		&& nanosleep(&pause, 0) == 0 && read(t, &n, 8) == 8 && n >= 5
		&& timerfd_gettime(t, &got) == 0 && got.it_interval.tv_sec == 0
		&& got.it_interval.tv_nsec == 5 * ms && got.it_value.tv_sec == 0
		&& got.it_value.tv_nsec > 0 && got.it_value.tv_nsec <= 5 * ms;
	/* Edge-triggered epoll sees each expiration after a read. */
	struct epoll_event ev = {.events = EPOLLIN | EPOLLET, .data.u64 = 7}, e;

	int ep = epoll_create1(0);
	ok = ok && ep >= 0 && epoll_ctl(ep, EPOLL_CTL_ADD, t, &ev) == 0
		&& epoll_wait(ep, &e, 1, -1) == 1 && e.events == EPOLLIN && e.data.u64 == 7
		&& read(t, &n, 8) == 8 && n >= 1
		&& epoll_wait(ep, &e, 1, -1) == 1 && read(t, &n, 8) == 8 && n >= 1;
	if (ep >= 0)
		close(ep);
	/* An absolute time that passed expires at once. */
	struct timespec now;
	clock_gettime(CLOCK_MONOTONIC, &now);
	struct itimerspec past = {.it_value = now};
	int file = open(GREETING, O_RDONLY);

	ok = ok && file >= 0 && timerfd_settime(t, TFD_TIMER_ABSTIME, &past, &old) == 0
		&& old.it_interval.tv_nsec == 5 * ms && read(t, &n, 8) == 8 && n == 1
		&& timerfd_settime(t, 0, &off, 0) == 0 && fcntl(t, F_SETFL, O_NONBLOCK) == 0
		&& read(t, &n, 8) == -1 && errno == EAGAIN
		&& timerfd_settime(t, 0, &bad, 0) == -1 && errno == EINVAL
		&& timerfd_settime(t, 2, &once, 0) == -1 && errno == EINVAL
		&& timerfd_settime(999, 0, &once, 0) == -1 && errno == EBADF
		&& timerfd_gettime(file, &got) == -1 && errno == EINVAL
		&& write(t, &n, 8) == -1 && errno == EINVAL
		&& lseek(t, 0, SEEK_SET) == -1 && errno == ESPIPE;
	if (file >= 0)

		close(file);
	char *args[] = { "spawn-child", "closed", "9", 0 };
	pid_t pid;
	int status;
	ok = ok && dup2(t, 9) == 9
		&& posix_spawn(&pid, "/system/bin/spawn-child", 0, 0, args, 0) == 0
		&& waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 7;
	close(9);
	close(t);
	return ok;
}

/* An epoll instance is ready for poll and for other instances while it
   has an event, also after a wait reported a level-triggered entry that
   is still ready. Instances may not watch each other in a loop. A
   one-shot entry reports once until it is changed, EPOLLPRI is never
   reported, and EPOLLEXCLUSIVE is accepted. */
static int epolls_nest(void)

{
	int p[2];
	char c;
	struct epoll_event ev = {.events = EPOLLIN | EPOLLPRI | EPOLLEXCLUSIVE, .data.u64 = 1};
	struct epoll_event got[2];
	int inner = epoll_create1(0), outer = epoll_create1(0);
	if (inner < 0 || outer < 0 || pipe(p))
		return 0;
	struct pollfd pf = {.fd = inner, .events = POLLIN};
	int ok = epoll_ctl(inner, EPOLL_CTL_ADD, p[0], &ev) == 0 && poll(&pf, 1, 0) == 0;

	ev = (struct epoll_event){.events = EPOLLIN, .data.u64 = 2};
	ok = ok && epoll_ctl(outer, EPOLL_CTL_ADD, inner, &ev) == 0
		&& epoll_ctl(inner, EPOLL_CTL_ADD, outer, &ev) == -1 && errno == ELOOP
		&& epoll_wait(outer, got, 2, 0) == 0 && write(p[1], "x", 1) == 1
		&& poll(&pf, 1, -1) == 1 && pf.revents == POLLIN
		&& epoll_wait(outer, got, 2, -1) == 1 && got[0].events == EPOLLIN
		&& got[0].data.u64 == 2
		&& epoll_wait(inner, got, 2, 0) == 1 && got[0].events == EPOLLIN
		&& got[0].data.u64 == 1
		&& poll(&pf, 1, 0) == 1 && read(p[0], &c, 1) == 1
		&& epoll_wait(inner, got, 2, 0) == 0 && poll(&pf, 1, 0) == 0;

	ev = (struct epoll_event){.events = EPOLLIN | EPOLLONESHOT, .data.u64 = 3};
	ok = ok && epoll_ctl(inner, EPOLL_CTL_MOD, p[0], &ev) == 0 && write(p[1], "y", 1) == 1
		&& epoll_wait(inner, got, 2, 0) == 1 && got[0].data.u64 == 3
		&& epoll_wait(inner, got, 2, 0) == 0
		&& epoll_ctl(inner, EPOLL_CTL_MOD, p[0], &ev) == 0
		&& epoll_wait(inner, got, 2, 0) == 1;
	close(p[0]);
	close(p[1]);
	close(outer);
	close(inner);
	return ok;
}

/* The boot image has no /system/config/hostname, so the host name is mikros. */
static int host_name_defaults(void)
{
	char name[65];
	struct utsname uts;
	if (gethostname(name, sizeof name) != 0 || strcmp(name, "mikros") != 0)

		return 0;
	if (uname(&uts) != 0 || strcmp(uts.sysname, "Mikros") != 0
	    || strcmp(uts.nodename, "mikros") != 0)
		return 0;
	errno = 0;
	return sethostname("other", 5) == -1 && errno == EPERM;
}

/* sysinfo, sysconf and get_phys_pages report the frames of the kernel's
 * frame allocator in pages of 4096 bytes, with nothing else. */
static int memory_is_reported(void)

{
	struct sysinfo info;
	memset(&info, 0xff, sizeof info);
	if (sysinfo(&info) != 0 || info.mem_unit != 4096 || info.totalram == 0)
		return 0;
	if (info.freeram > info.totalram || info.uptime != 0 || info.procs != 0)
		return 0;
	long pages = sysconf(_SC_PHYS_PAGES);
	long free = sysconf(_SC_AVPHYS_PAGES);
	return pages == (long)info.totalram && free > 0 && free <= pages &&
	       get_phys_pages() == pages && sysconf(_SC_PAGESIZE) == 4096;
}

/* Descriptor 0, which the launcher probe starts this program without, is
   reserved: it fails as a closed descriptor does, and no call that picks
   the lowest free descriptor returns it. dup2 places a descriptor on a
   reserved one, here 2 when it is reserved too, and close releases one,
   which is then allocated as any other. Started with descriptor 0 open,
   there is nothing to check. */
static int standard_descriptors_are_reserved(void)

{
	if (fcntl(0, F_GETFD) != -1)
		return 1;
	char c;
	struct pollfd p = {.fd = 0, .events = POLLIN};
	if (errno != EBADF || read(0, &c, 1) != -1 || errno != EBADF)
		return 0;
	if (poll(&p, 1, 0) != 1 || p.revents != POLLNVAL)

		return 0;
	if (dup2(0, 9) != -1 || errno != EBADF)
		return 0;
	int fd = open(GREETING, O_RDONLY), copy = dup(1), ends[2];
	int piped = pipe(ends) == 0;
	int lowest = fd > 0 && copy > 0 && piped && ends[0] > 0 && ends[1] > 0;
	close(fd);
	close(copy);

	if (piped) {
		close(ends[0]);
		close(ends[1]);
	}
	if (!lowest)
		return 0;
	if (fcntl(2, F_GETFD) == -1 && (dup2(1, 2) != 2 || close(2) != 0))
		return 0;

	if (close(0) != -1 || errno != EBADF)
		return 0;
	fd = open(GREETING, O_RDONLY);
	if (fd != 0)
		return 0;
	close(fd);
	return 1;
}

int main(int argc, char **argv)
{
	if (argc != 2)
		return 1;
	if (!monotonic_agrees())
		return 2;
	if (!cpu_time_counts(CLOCK_PROCESS_CPUTIME_ID))
		return 3;
	if (!cpu_time_counts(CLOCK_THREAD_CPUTIME_ID))
		return 4;
	if (!realtime_waits_for_the_time_page())

		return 5;
	if (!realtime_from_the_time_page())
		return 6;
	struct timespec ts;
	if (clock_gettime(42, &ts) != -1 || errno != EINVAL)
		return 7;
	if (mikros_abi_level() != 0)
		return 8;
	if (!stdio_reads_a_file())
		return 9;
	if (!descriptors_share_offsets())
		return 10;

	if (!open_fails_as_it_should())
		return 11;
	if (!close_on_exec_is_kept())
		return 12;
	if (!stat_reports_attributes())
		return 13;
	if (!directory_lists_its_entries())
		return 14;
	if (!current_directory_moves())
		return 15;
	if (!links_resolve())

		return 16;
	if (!files_map())
		return 17;
	if (!access_checks_rights())
		return 18;
	if (!futexes_wait_and_wake())
		return 19;
	if (!threads_run())
		return 20;
	if (!signals_are_handled())
		return 21;
	if (!signals_wait())

		return 22;
	if (!pipes_carry_data())
		return 23;
	if (!processes_are_signalled())
		return 24;
	if (!no_children_to_wait_for())
		return 25;
	if (!programs_are_spawned())
		return 26;
	if (!pipes_are_polled())
		return 27;

	if (!dev_files_work())
		return 28;
	if (!sleeps_end_in_time())
		return 29;
	if (!groups_and_sessions())
		return 30;
	if (!stops_are_reported())
		return 31;
	if (!pipes_are_selected())
		return 32;
	if (!masks_apply_to_waits())
		return 33;

	if (!epolls_report_streams())
		return 35;
	if (!epolls_nest())
		return 36;
	if (!timerfds_count_expirations())
		return 37;
	if (!host_name_defaults())
		return 38;
	if (!scripts_are_run())
		return 39;
	if (!memory_is_reported())
		return 40;

	if (!standard_descriptors_are_reserved())
		return 41;
	if (!affinity_run())
		return 42;
	char *copy = malloc(64);
	if (!copy)
		return 34;
	snprintf(copy, 64, "hello, %s", argv[1]);
	puts(copy);
	free(copy);
	return 0;
}
