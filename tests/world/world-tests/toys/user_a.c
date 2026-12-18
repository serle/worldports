/* Uses b_fn and who, which base.c defines, and does not record the file that has them. */
int b_fn(void);
const char *who(void);
int a_fn(void) { return b_fn() + 100; }
const char *a_asks(void) { return who(); }
