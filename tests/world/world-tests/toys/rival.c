/* Defines who, as base.c does, and calls its own exported who. */
const char *who(void) { return "rival"; }
const char *rival_asks(void) { return who(); }
