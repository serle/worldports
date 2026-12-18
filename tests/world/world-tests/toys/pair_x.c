/* One half of a pair that only loads together: it calls the other half's y_twice and does not
   record that it needs the other half's file. */
int y_twice(void);
int x_base(void) { return 3; }
int x_fn(void) { return y_twice() + 10; }
