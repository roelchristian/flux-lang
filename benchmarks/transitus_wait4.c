/* Linux-only native trampoline. A fresh exec avoids a large Python runner
 * contributing its memory watermark to the measured Flux command. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>

int main(int argc, char **argv) {
    int pipefd[2], status;
    struct rusage use;
    pid_t child, observed;
    if (argc < 3 || pipe2(pipefd, O_CLOEXEC) != 0)
        return 125;
    child = fork();
    if (child < 0)
        return 125;
    if (!child) {
        close(pipefd[0]);
        execv(argv[2], argv + 2);
        /* An unlaunched command is not an observation. */
        if (write(pipefd[1], "!", 1) < 0)
            _exit(126);
        _exit(125);
    }
    close(pipefd[1]);
    do {
        observed = wait4(child, &status, 0, &use);
    } while (observed < 0 && errno == EINTR);
    char problem;
    ssize_t marker;
    do {
        marker = read(pipefd[0], &problem, 1);
    } while (marker < 0 && errno == EINTR);
    close(pipefd[0]);
    if (observed != child || marker != 0 || !WIFEXITED(status) || use.ru_maxrss < 0)
        return 125;
    FILE *out = fopen(argv[1], "wx");
    if (!out)
        return 125;
    int written = fprintf(out, "%ld\n", use.ru_maxrss);
    if (fclose(out) || written < 0)
        return 125;
    return WEXITSTATUS(status);
}
