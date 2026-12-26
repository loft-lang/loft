# @PLN91 — `map` and `filter` as generators

**The family:** every program that calls `map` or `filter`.

**The rules:** `@FR-I-Map`, `@FR-I-Filter` and decision `@C212` — one evaluation for a chain,
whatever it is over; a combinator never changes its source.

## The form, on both sides

- **Over a cursor** (`nums(7).map(dbl)`, `(v as iterator<integer>).map(dbl)`): a plain call of
  the standard library's generic generator (`default/05_coroutine.loft`), instantiated for the
  item and the answer: `___gen_1 = i_15integer#integer_t_8iterator_map(n_nums(7), <dbl>)`, then
  the cursor loop (`OpCoroutineNext`, `OpCoroutineExhausted`).  No vector.
- **Over a vector or a keyed collection** (`v.map(dbl)`): the same call over the source's
  cursor, collected by the comprehension a program writes, `[for x in <cursor> { x }]`.
- **Walked at once** — by the next stage, a `for`, a comprehension or `reduce` — the walker
  takes the cursor and the vector is never built.
- **Refused:** a callback named at the call that writes through its record or collection
  parameter, read once every body is elaborated, and `x#index`, `x#last`, `x#remove` in a
  `for` directly over a chain.

The image the gate compares is taken after the two rewrites that settle a chain before the
scope pass (`@FR-R-GenInline`'s early clause, `@FR-R-CursorPlain`), so a chain over a vector
that one loop walks is already the counted loop over that vector there.

## Where each part lives

| part | Rust | the port |
|---|---|---|
| a stage's cursor, its collection, the takeover | `Parser::stage_cursor`, `collect_stage`, `collected_cursor`, `walk_chain_cursor` (`src/parser/collections.rs`) | `selfhost/src/el_ex_chain.loft` |
| the takeover's walkers | `parse_for`, the comprehension, `reduce` in `dispatch_call` | `for_expr` and `comprehension_into` (`el_ex_loop.loft`), the two call spellings (`el_ex_member.loft`) |
| a method on a cursor | the method selection | `el_ex_member::find_fn`, the `iterator<T>` arm of `el_ex_generic::bind_type_vars` |
| the cursor a stage is over | `cursor_cast` | `el_ex_cast::cursor_cast_value`, the half of the cast that takes a value |
| the argument checks | `parse_map`, `parse_filter_validate` | `el_ex_chain::map_call`, `filter_call`: the count, the source, the callback's kind and its one parameter, a `const` collection's elements |
| the callback's hint | the special form's, when the program declares no function of the name | the argument loop of the two call spellings (`el_ex_member.loft`), `el_ex_loop::special_form_hint` |
| the callback refusal | `report_chain_callback_writes`, from `after_pass2` | `el_ex_chain::report_callback_writes`, from `el_chain_settle::run` |
| the two rewrites | `gen_inline::rewrite_program_early`, `cursor_plain::rewrite_program` | `ir_gen_inline`, `ir_cursor_plain`, run by `el_chain_settle::run` in every driver that settles a program |
| a chain bound to the local its stage reads | the comprehension's block snapshot (`build_comprehension_code`, `snapshot_read_destination`) | `el_ex_loop::comprehension_value`, for a collected chain: `combinator_self_snapshot` |
| a closure handed to a call | `handed_closure_replaces` (`src/parser/walk_replace.rs`) | `el_walk_replace::handed_closure_replaces`, at the four call arms of its two walkers |
| a chain in a sandboxed function | `admit_capabilities`: an instance of a standard-library template is admitted as the template is, and carries its gate (`src/sandbox.rs`, `src/parser/generics.rs`) | `sandbox::declared_in_std`, `cap_of_def`; `el_ex_instance::signature_instance` |
| a chain over a keyed collection in a template | the instance calls its own instance of the generator the cursor walks (`rewrite_generic_type_defaults`, `src/parser/monomorph.rs`) | `el_ex_instance::lower_tv_blocks`; `collect_nested` leaves that call to it |

The port builds the collecting comprehension from syntax it adds for the stage
(`__chain_item`, `__chain_stage`), so the builder that builds every other comprehension builds
this one.

## What the image shows of the form

Each is a fact of Rust's front end that the port repeats, with where it repeats it.

- **A collected chain in the method spelling is a span around its block** (`v.map(f)`, not
  `map(v, f)`): every chained step is wrapped at its own position.  `method_call_on`
  (`el_ex_member.loft`) wraps the two results.
- **A vector type the collecting comprehension is the first to make is positioned `1:53`**, the
  end of the text Rust parses for it, and its one statement stands at `1:50` in the state
  trace: `El.chain_collecting`, read by `el_schema::make_vector_def` and `el_trace::vars`.
- **A short lambda's parameter takes the type the second pass hints**, also where the first
  pass typed it otherwise (a lambda after a collected text chain is typed by the chain's item):
  `el_definitions.loft`, where a lambda's attributes are settled.
- **The element temporary of a record comprehension read as a value with no declared element
  keeps its placeholder type** (`ref(boolean)` in the image); a declared or an assigned one is
  typed by its record: `comprehension_into`.
- **An integer element with no push operator of its own** (a two-byte one, a nullable narrow
  one) is written into an element the vector makes, as a vector literal writes it:
  `comprehension_into`'s `wrote`.
- **A write reaches a cursor it follows, or one whose walk shares an open loop with it**
  (`walk_replace`'s reach; `LOFT_NO_WALK_LOOP_REACH=1` restores "any loop").  The port names
  each open `for` and `while` (`el_vars::open_loops`) and records the names with the cursor and
  with the write (`el_walk_replace.loft`).
- **A nullable item of an instance's generator rides the default channel as its base does**
  (`iterator<T>` at `T = i8?`): `el_types::carried_step`.
- **A `|x|` parameter is re-typed from the second pass's hint**, so what it borrows is what
  that hint names: after a stage that was collected, the `__chain_item` of the comprehension
  that collected it — a variable of the calling function — and never what the first pass
  predicted (`ws.map(|w| { w }).filter(|s| { len(s) > 1 })`): `el_definitions::parse_function`.
- **A bind's literal receiver is marked an inline ref by the first pass alone**
  (`d = [1, 2, 3].map(f)`): the second pass knows the receiver before it builds it and marks
  nothing, and the name it gives it there is one a collected chain's own vector has shifted —
  `el_ex_literal::vector_value`.
- **The plain twin of an instance is found by its name among the definitions of the instance's
  own source** (`ir_cursor_plain::plain_twin`): while a program is elaborated the bundle names
  no source yet.

## Not carried by the port

- The hint Rust adds when the second argument is a local that shadows a function
  (`refuse_function_argument`); the port gives the refusal without it.
- `report_chain_callback_writes` skips a callback whose line already carries a
  `const-to-plain-parameter` report; the port reports both.

## Open in the family

Each is a difference the gate shows on a small program; none is in the chain's own lowering.

- **A chain over tuple elements** (`[0, 1].map(|i| { (i, "m{i}") })`): the port positions the
  tuple's record definition at the callback, Rust after the call; and an instance of a generic
  that walks a vector of tuples declares the walk's work ref at the head of its body, which
  Rust does not (`fn count<T>(v: vector<T>)` over tuples shows it without any chain).
- **A returned loop variable of a generator** (`for r in pts() { if … { return r; } }`): Rust
  copies it into the return buffer, the port renames the buffer onto it.
- **A function answering either a collected result or a parameter** (`if c { ps.filter(f) }
  else { ps }`): the result's borrows differ.
- **A comprehension written as a method's receiver** (`[for …].filter(f)`): the port makes the
  comprehension's vector before its loop variables, Rust after.
- **A yield of an existing record that holds more than plain scalars and texts**: the port
  refuses it (`tests/coroutine_view.rs`'s program is the guard still to pass).
- **The first pass's traced borrow of a collected chain's element temporary**, where the
  generated code and the function state agree: in Rust it borrows the local the statement
  binds, in the port nothing (`LOFT_STATE_TRACE`; the gate does not judge it).
- **The refusals** (a callback that writes its parameter, `x#index` over a chain) are not
  compared by the gate, which skips a program Rust refuses.

## Checking it

```
python3 selfhost/front/elab_gate.py --diff <probe.loft …>
python3 selfhost/bench/passes_survey.py <probe.loft …>
```

The first compares the two front ends after the rewrites above; the second compares the
passes after the scope pass.  The guards are the programs of `tests/coroutine_vector.rs`,
`tests/coroutine_capture.rs` and `tests/coroutine_view.rs` (the last one open, above).
A probe set worth keeping when this family is touched: each source (a generator, a cursor
cast, a vector, a keyed collection), each callback (a named function, a lambda, a lambda that
captures), each walker (a `for`, a bind, a comprehension, `reduce`, a reversed walk), a chain
of two and of three stages, and a record, a text and an integer element.
