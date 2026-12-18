/* A second user of base.c's b_fn, unrecorded; it reports whether it can see user_a.c's a_fn. */
int b_fn(void);
__attribute__((weak)) int a_fn(void);
int t_fn(void) { return b_fn() + 1000; }
int t_sees_a(void) { return a_fn != 0; }
