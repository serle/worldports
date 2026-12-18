/* Uses who if some file has it: a weak reference, which a missing definition leaves null. */
__attribute__((weak)) const char *who(void);
int weak_sees_who(void) { return who != 0; }
