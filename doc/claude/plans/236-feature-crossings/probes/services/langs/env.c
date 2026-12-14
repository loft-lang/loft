#include <stdio.h>
#include <stdlib.h>
int main(void) { const char *e = getenv("LOFT_S09_EMPTY"), *u = getenv("LOFT_S09_UNSET");
  printf("\"%s\" %s\n", e ? e : "(null)", u ? "set" : "NULL"); return 0; }
