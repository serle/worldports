/* A library outside every set: it calls clash_answer, which it expects from the dependency it
   records, bystander_dep.c. */
int clash_answer(void);
int bystander_answer(void) { return clash_answer(); }
