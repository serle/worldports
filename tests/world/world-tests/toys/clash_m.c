/* A member that defines clash_answer, a name a bystander's own dependency defines too, and
   needs clash_n.c's n_fn, unrecorded. */
int n_fn(void);
int clash_answer(void) { return 1; }
int m_fn(void) { return n_fn() + clash_answer(); }
