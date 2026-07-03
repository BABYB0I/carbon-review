#include "helper.h"
#include <cstdio>

void helper_func() {
    char buf[10];
    sprintf(buf, "%s", "too long string here");
    printf("%s\n", buf);
}
