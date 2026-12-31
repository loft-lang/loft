# What the two defaults change in the C (step 4a)

The C of 3,748 programs (the suite's rules, `bench`, `tests/docs`, `tests/comparisons`), each with
one of the two on against neither, on `0bdc59ade9`; 573 have no C in either form (a refusal, a
feature the C backend does not carry).  The variables were renamed by their first use and the
declarations set aside before two functions were compared.

## The numbering by the code

3,160 programs change.

- 1,547 are equal then.
- 1,608 hold the same statements in another order: start values, the taking of buffers, the
  releases of values side by side.
- 5 differ in more:

| program | reason |
|---|---|
| `layout/L-Null-Which/2443-a-struct-enum-element-read-off-a-call-borrows-the-vector` | a function hands its work buffer on to its caller, which it refused where the first pass had numbered the buffer before an argument |
| `paths/Path-Sep/3245-a-path-that-folds-to-nothing-is-the-working-directory` | the same |
| `calls/F-Ret/a-recursive-answer-returned-early-is-the-callers-own` | a call site finds its own buffer by its place, not by a name: one record fewer is made |
| `heap/H-FreeAll/3545-a-returned-choice-behind-a-default-hands-its-copy-to-the-caller` | the same: the site takes another buffer, as many as before |
| `heap/H-Free/a-tail-match-answer-materialised-into-a-work-ref-is-freed-once` | the releases stand in another order, so two exits share one block |

## The pinned return class

32 programs change.  Each passes on both backends with the leak and the double-release checks, as
the five above do.

**The caller no longer prepares a record for a call that answers its argument or a store of its own.**

- `binding/B-Copy/a-binding-from-a-value-branch-copies-the-arm-it-takes`
- `calls/F-Ret/a-call-handed-the-callers-own-return-buffer-is-not-adopted`
- `calls/F-Ret/a-returned-arm-borrowing-a-lifted-argument-beside-an-arm-borrowing-a-parameter-is-copied`
- `calls/F-Ret/a-returned-branch-binds-each-arm-when-one-arm-is-a-literal-or-a-chain`
- `calls/F-Return/a-function-answers-the-value-its-return-or-its-tail-names`
- `heap/H-RefHome/3491-a-record-named-by-what-a-function-answers-is-read-where-it-lasts`
- `ownership/O-Buffer/3057-a-returned-nullable-local-a-call-may-leave-viewing-a-temporary-keeps-its-own-store`
- `ownership/O-Buffer/a-callee-that-never-rebinds-its-buffer-hands-it-back-and-one-that-may-rebind-it-releases-what-it-made`
- `ownership/O-Buffer/a-forwarded-result-buffer-is-the-callers-until-the-frame-mints-one`
- `ownership/O-Complete/2671-a-joined-local-answered-on-one-arm-of-a-join-return-releases-its-stores`
- `ownership/O-Derived/a-call-argument-a-recursive-join-answers-is-not-freed-before-the-return`
- `rewrites/R-Rebind/a-composition-whose-outer-callee-answers-its-parameter-keeps-the-callers-buffer`

**An argument an instance of a generic may answer is held in a name of its own.**

- `calls/F-Rec/a-recursive-call-gets-its-own-frame`
- `interfaces/G-Gen/an-unbounded-variable-moves-values-and-a-bound-adds-methods`
- `interfaces/G-Iface/an-interface-is-a-set-of-signatures-a-generic-calls`
- `operators/Op-Back/every-operator-form-reaches-the-definition-that-compiles`
- `rewrites/R-TailSelf/a-tail-self-call-the-frame-cannot-jump-warns`
- `rewrites/R-ValueRecord/157-value-tail`
- `types/N-Shape/an-operator-reads-the-type-under-a-literal-operand`
- `tests/docs/25-generics`

**One more release of a buffer that is still null there, which does nothing.**

- `heap/H-FreeAll/3545-a-returned-choice-behind-a-default-hands-its-copy-to-the-caller`
- `heap/H-FreeTwice/3542-an-answered-choice-behind-a-default-is-released-by-the-caller-alone`
- `heap/H-FreeTwice/3546-a-choice-behind-a-default-bound-again-has-one-owner`
- `heap/H-FreeTwice/3564-a-name-that-takes-a-checked-answer-and-is-returned-on-one-path-releases-it-once`
- `heap/H-FreeTwice/3588-a-returned-choice-with-a-default-releases-each-record-once`
- `ownership/O-Buffer/a-returned-adopter-of-a-delivered-literal-releases-it-once`
- `ownership/O-Move/2697-a-renamed-buffer-bound-from-a-handed-back-lift-releases-it-once`
- `ownership/O-Witness/2689-a-witnessed-local-that-adopts-a-delivered-literal-is-its-one-owner`
- `ownership/O-Witness/2691-a-witnessed-source-of-a-join-return-is-released-where-another-is-answered`
- `types/N-Store/1994-a-null-stored-into-a-dense-record-slot-reads-back-null`

**An answer that may be the argument is taken in another form: copied where it is, taken over where it is not.**

- `rewrites/R-TailSelf/a-result-held-in-a-store-is-delivered-as-the-call-would`
- `types/N-Store/2006-a-returned-field-of-a-record-that-is-null-is-null`
