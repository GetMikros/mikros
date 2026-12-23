/* A C program for the C library tests: it makes, changes, links,
 * renames and removes files and folders in a folder of its own below
 * the folder named by its argument, which must be writable, runs a
 * program copied there, and exits with 0 when every check below
 * passed, and with the number of the first check that failed otherwise,
 * after printing what failed. It also checks the machine name, process
 * priorities, the boot clock, and the user and groups of ada, an
 * administrator, who runs it. Given `--umask`, it exits with its file
 * creation mask instead. */

#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <mikros/process.h>
#include <pwd.h>
#include <sched.h>
#include <spawn.h>

#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/resource.h>
#include <sys/statvfs.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;

static int step;

#define CHECK(cond)                                                          \
	do {                                                                 \
		step++;                                                      \
		if (!(cond)) {                                               \
			printf("files-c: check %d failed: %s (errno %d)\n", \
			       step, #cond, errno);                          \
			return step;                                         \
		}                                                            \
	} while (0)

static int fails_with(int result, int error)
{
	return result == -1 && errno == error;
}

/* Copies the file `from` to the new file `to`, and returns 0 when it
 * did. */
static int copy(const char *from, const char *to)

{
	char buffer[4096];
	ssize_t n;
	int in = open(from, O_RDONLY), out = open(to, O_WRONLY | O_CREAT | O_EXCL, 0755);
	if (in < 0 || out < 0)
		return -1;
	while ((n = read(in, buffer, sizeof buffer)) > 0)
		if (write(out, buffer, n) != n)
			return -1;
	return n == 0 && close(in) == 0 && close(out) == 0 ? 0 : -1;
}

int main(int argc, char **argv)
{
	char dir[256], a[300], b[300], c[300], s[300], sub[300], prog[300], target[64];
	struct stat st;
	struct statvfs vfs;
	pid_t pid;
	int status;
	if (argc == 2 && strcmp(argv[1], "--umask") == 0)
		return umask(0);

	if (argc != 2)
		return 100;
	snprintf(dir, sizeof dir, "%s/files-c", argv[1]);
	snprintf(a, sizeof a, "%s/a", dir);
	snprintf(b, sizeof b, "%s/b", dir);
	snprintf(c, sizeof c, "%s/c", dir);
	snprintf(s, sizeof s, "%s/s", dir);
	snprintf(sub, sizeof sub, "%s/sub", dir);
	snprintf(prog, sizeof prog, "%s/prog", dir);

	/* Folders. */
	CHECK(mkdir(dir, 0755) == 0);
	CHECK(fails_with(mkdir(dir, 0755), EEXIST));
	CHECK(stat(dir, &st) == 0 && S_ISDIR(st.st_mode));
	CHECK(mkdir(sub, 0700) == 0);
	CHECK(rmdir(sub) == 0);
	CHECK(fails_with(rmdir(sub), ENOENT));

	/* The file creation mask, 022 from the session, clears its bits from
	 * what is made, and a child starts with it. */
	char *child[] = {"files-c", "--umask", NULL};
	CHECK(umask(077) == 022);
	CHECK(mkdir(sub, 0777) == 0 && stat(sub, &st) == 0 && (st.st_mode & 0777) == 0700);
	CHECK(rmdir(sub) == 0);
	int made = open(a, O_CREAT | O_WRONLY | O_EXCL, 0666);
	CHECK(made >= 0 && fstat(made, &st) == 0 && (st.st_mode & 0777) == 0600);
	CHECK(close(made) == 0 && unlink(a) == 0);
	CHECK(posix_spawn(&pid, "/system/bin/files-c", NULL, NULL, child, environ) == 0);
	CHECK(waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 077);
	CHECK(umask(022) == 077);

	/* A file, its size, mode and times. */
	int fd = open(a, O_CREAT | O_WRONLY | O_TRUNC, 0644);
	CHECK(fd >= 0 && write(fd, "hello", 5) == 5);
	CHECK(truncate(a, 2) == 0 && stat(a, &st) == 0 && st.st_size == 2);
	CHECK(ftruncate(fd, 4) == 0 && fstat(fd, &st) == 0 && st.st_size == 4);
	CHECK(chmod(a, 0600) == 0 && stat(a, &st) == 0 && (st.st_mode & 07777) == 0600);
	CHECK(fchmod(fd, 0640) == 0 && fstat(fd, &st) == 0 && (st.st_mode & 07777) == 0640);
	struct timespec times[2] = {{1000, 0}, {2000, 500}};
	CHECK(utimensat(AT_FDCWD, a, times, 0) == 0);
	CHECK(stat(a, &st) == 0 && st.st_atime == 1000 && st.st_mtime == 2000);
	struct timespec omit[2] = {{0, UTIME_OMIT}, {3000, 0}};

	CHECK(utimensat(AT_FDCWD, a, omit, 0) == 0);
	CHECK(stat(a, &st) == 0 && st.st_atime == 1000 && st.st_mtime == 3000);
	/* Now is known once the time service gave the time. */
	struct timespec now;
	if (clock_gettime(CLOCK_REALTIME, &now) == 0)
		CHECK(futimens(fd, NULL) == 0 && fstat(fd, &st) == 0 && st.st_mtime >= now.tv_sec);
	else
		CHECK(fails_with(futimens(fd, NULL), EAGAIN));
	struct timespec later[2] = {{4000, 0}, {5000, 0}};
	CHECK(futimens(fd, later) == 0 && fstat(fd, &st) == 0 && st.st_mtime == 5000);
	CHECK(fsync(fd) == 0 && fdatasync(fd) == 0);
	CHECK(close(fd) == 0);

	/* Owners do not change. */
	CHECK(stat(a, &st) == 0 && chown(a, st.st_uid, (gid_t)-1) == 0);
	CHECK(fails_with(chown(a, st.st_uid + 1, (gid_t)-1), EPERM));

	/* Links and renames. */
	CHECK(link(a, b) == 0 && stat(a, &st) == 0 && st.st_nlink == 2);
	CHECK(symlink("a", s) == 0);
	ssize_t n = readlink(s, target, sizeof target - 1);
	CHECK(n == 1 && target[0] == 'a');
	CHECK(lstat(s, &st) == 0 && S_ISLNK(st.st_mode));
	CHECK(rename(b, c) == 0 && fails_with(stat(b, &st), ENOENT) && stat(c, &st) == 0);
	CHECK(fails_with(rmdir(dir), ENOTEMPTY));
	CHECK(fails_with(unlink(dir), EISDIR) || fails_with(unlink(dir), EPERM));

	/* The file system. */
	CHECK(statvfs(dir, &vfs) == 0 && vfs.f_bsize > 0 && vfs.f_blocks > 0);

	/* A program in the home folder runs once its mode lets it. */
	char *arguments[] = {prog, NULL};
	CHECK(copy("/system/bin/true", prog) == 0 && chmod(prog, 0644) == 0);
	CHECK(posix_spawn(&pid, prog, NULL, NULL, arguments, environ) == EACCES);
	CHECK(chmod(prog, 0755) == 0);
	CHECK(posix_spawn(&pid, prog, NULL, NULL, arguments, environ) == 0);
	CHECK(waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0);
	CHECK(unlink(prog) == 0);

	/* Command-line tools have the other volumes. */
	CHECK(stat("/volumes", &st) == 0 && S_ISDIR(st.st_mode));

	/* The machine, priorities, which never change, and the time since
	 * boot, which is the monotonic clock's. */
	struct utsname names;
	CHECK(uname(&names) == 0 && strcmp(names.machine, "x86_64") == 0);
	errno = 0;
	CHECK(getpriority(PRIO_PROCESS, 0) == 0 && errno == 0);
	CHECK(fails_with(setpriority(PRIO_PROCESS, 0, 0), EPERM));

	CHECK(nice(0) == 0 && fails_with(nice(1), EPERM));
	/* Yielding the processor succeeds, also as pthread_yield, which the
	 * C library exports without a header declaring it. */
	extern int pthread_yield(void);
	CHECK(sched_yield() == 0 && pthread_yield() == 0);
	/* The process manager lists the caller and describes it, and has
	 * no process 999999. */
	pid_t pids[256];

	ssize_t listed = mikros_process_list(pids, 256);
	int listed_self = 0;
	for (ssize_t i = 0; i < listed && i < 256; i++)
		listed_self |= pids[i] == getpid();
	CHECK(listed > 0 && listed_self && mikros_process_list(NULL, 0) > 0);
	struct mikros_process_info own;

	CHECK(mikros_process_info(getpid(), &own) == 0 && own.pid == getpid()
	      && own.parent == getppid() && own.user == getuid()
	      && strcmp(own.app_id, "system.cli") == 0
	      && strstr(own.path, "files-c") != NULL);
	CHECK(fails_with(mikros_process_info(999999, &own), ESRCH));
	struct timespec mono, boot;
	CHECK(clock_gettime(CLOCK_MONOTONIC, &mono) == 0 && clock_gettime(CLOCK_BOOTTIME, &boot) == 0);
	CHECK(boot.tv_sec > mono.tv_sec || (boot.tv_sec == mono.tv_sec && boot.tv_nsec >= mono.tv_nsec));

	/* The user, also the group, and the groups of an administrator. */
	uid_t uid = getuid();
	gid_t groups[4];
	CHECK(uid != 0 && geteuid() == uid && getgid() == uid && getegid() == uid);
	CHECK(getgroups(0, NULL) == 2 && getgroups(4, groups) == 2);
	CHECK(groups[0] == uid && groups[1] == 1);

	/* Users and groups, from the accounts service. */
	struct passwd *pw = getpwuid(uid), entry, *found;
	CHECK(pw && strcmp(pw->pw_name, "ada") == 0 && strcmp(pw->pw_gecos, "Ada") == 0);
	CHECK(strcmp(pw->pw_dir, "/users/ada") == 0 && strcmp(pw->pw_shell, "/system/bin/msh") == 0);
	CHECK(pw->pw_gid == uid && (pw = getpwnam("ada")) && pw->pw_uid == uid);
	CHECK((pw = getpwuid(0)) && strcmp(pw->pw_name, "system") == 0 && strcmp(pw->pw_dir, "/") == 0);
	errno = 0;

	CHECK(!getpwnam("nobody") && errno == 0);
	struct group *gr = getgrgid(1);
	CHECK(gr && strcmp(gr->gr_name, "admin") == 0 && gr->gr_mem[0] && !gr->gr_mem[1]);
	CHECK(strcmp(gr->gr_mem[0], "ada") == 0);
	CHECK((gr = getgrnam("ada")) && gr->gr_gid == uid && !gr->gr_mem[0]);
	char small[8];
	CHECK(getpwuid_r(uid, &entry, small, sizeof small, &found) == ERANGE && !found);

	/* Removing. */
	CHECK(unlink(s) == 0 && unlink(c) == 0 && unlink(a) == 0);
	CHECK(fails_with(unlink(a), ENOENT));
	CHECK(rmdir(dir) == 0);

	/* The folders above namespace entries cannot be changed. */
	CHECK(fails_with(mkdir("/files-c", 0755), EROFS));
	CHECK(fails_with(mkdir("/users", 0755), EEXIST));
	CHECK(fails_with(rmdir("/users"), EROFS));

	printf("files, world\n");
	return 0;
}
