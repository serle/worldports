/* The other half: it calls the first half's x_base, and records nothing either. */
int x_base(void);
int y_twice(void) { return x_base() * 2; }
