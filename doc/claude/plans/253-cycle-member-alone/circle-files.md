# 253 — The files of the elaborator that build their whole group

Of the 137 files that use each other, these 54 make the driver build all 137 after an edit of a body.  The
driver looks at no fact: a file is on this list when one of its functions is on a circle of calls that leaves the file
(`in_call_cycles`, `src/per_file_build.rs`).  Made with [cycle_files.py](probes/cycle_files.py) over the headers of
the whole build of `selfhost/bench/lil_elab.loft`; the edits are December 2026's commits.

- 49 files are on ONE circle, of 310 functions.  It is the parser reading an expression inside an
  expression (`el_ex_assign::expression`), so no move of a function takes it away.
- 5 are on small circles only: `el_ex_base`, `el_convert` and `el_truth` (7 functions, with three files of the large
  circle), `el_def_package` and `el_auto_use` (9 functions).

## If `el_ex_base::stored` moved

Read from the calls in the headers; nothing is moved.  The circle of 7:

`stored` > `el_convert::convert_store` > `el_truth::presence` > `el_ex_binary::present_check` >
`el_ex_operator::tuple_not_null` > `el_convert::convert_admitting` > `convert_store`, and `convert_store` >
`el_ex_closure::tuple_declared` > `stored`.

- **What goes along: nothing.**  Of the loft functions of the program `stored` calls two, `el_convert::convert_store` and
  `el_types::is_unknown`.  Its 24 callers, in 15 files, stay where they are and would name its new file.
- **What it frees: `el_ex_base` alone** (240 edits), whichever file of the circle takes it.  `el_convert` and
  `el_truth` stay on the circle: it closes without `stored` too, through `presence`.  `el_def_package` and
  `el_auto_use` are on the other circle.  No file comes on a circle that was on none.

| Edits | File | Functions on a circle | Of a circle of | The shortest circle through it |
|---|---|---|---|---|
| 367 | `el_ex_assign.loft` | 13 | 310 | el_ex_assign::expression_node > el_ex_place::declaration > el_ex_assign::expression > el_ex_assign::expression_node |
| 323 | `el_ex_place.loft` | 10 | 310 | el_ex_place::compound > el_ex_null::compound_discharge > el_ex_place::compound |
| 280 | `el_definitions.loft` | 2 | 310, 9 | el_definitions::parse_function > el_def_fields::hoisted_default > el_definitions::parse_function |
| 253 | `el_expressions.loft` | 1 | 310 | el_expressions::parse_code > el_ex_assign::parse_block > el_ex_assign::block_body > el_ex_assign::loop_marker > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_closure::lambda_expr > el_definitions::parse_function > el_expressions::parse_code |
| 246 | `el_ex_object.loft` | 8 | 310 | el_ex_object::destructure_assign > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_object::destructure_assign |
| 245 | `el_ex_into.loft` | 17 | 310 | el_ex_into::defer_forward_literal_fields > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_into::defer_forward_literal_fields |
| 240 | `el_ex_base.loft` | 1 | 7 | el_ex_base::stored > el_convert::convert_store > el_ex_closure::tuple_declared > el_ex_base::stored |
| 218 | `el_ex_call.loft` | 3 | 310 | el_ex_call::call_args_at > el_ex_instance::instance_for > el_ex_instance::instantiate > el_ex_instance::fill_all > el_ex_instance::fill_instance > el_ex_instance::lower_tv_blocks > el_ex_call::call_args > el_ex_call::call_args_at |
| 213 | `el_ex_vector.loft` | 18 | 310 | el_ex_vector::index > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_vector::index |
| 204 | `el_ex_loop.loft` | 22 | 310 | el_ex_loop::yield_expr > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_loop::yield_expr |
| 188 | `el_ex_null.loft` | 8 | 310 | el_ex_null::compound_discharge > el_ex_place::compound > el_ex_null::compound_discharge |
| 179 | `el_ex_closure.loft` | 5 | 310, 7 | el_ex_closure::tuple_declared > el_ex_base::stored > el_convert::convert_store > el_ex_closure::tuple_declared |
| 179 | `el_ex_tuple.loft` | 11 | 310 | el_ex_tuple::tuple_lit > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_tuple::tuple_lit |
| 174 | `el_ex_literal.loft` | 13 | 310 | el_ex_literal::read_against > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_loop::yield_expr > el_ex_literal::read_against |
| 171 | `el_ex_match.loft` | 10 | 310 | el_ex_match::slice_arm > el_ex_subpattern::sub_pattern > el_ex_subpattern::nested_sequences > el_ex_subpattern::nested_slice > el_ex_match::slice_arm |
| 163 | `el_ex_member.loft` | 14 | 310 | el_ex_member::member_inner > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_member::member > el_ex_member::member_inner |
| 162 | `el_ex_name.loft` | 11 | 310 | el_ex_name::is_expr > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_name::is_expr |
| 158 | `el_ex_return.loft` | 3 | 310, 2 | el_ex_return::tag_leaves > el_ex_slot::read_through_tag > el_ex_return::tag_leaves |
| 139 | `el_ex_pattern.loft` | 13 | 310 | el_ex_pattern::struct_alternative > el_ex_subpattern::sub_pattern > el_ex_subpattern::record_pattern > el_ex_pattern::struct_alternative |
| 136 | `el_dispatch.loft` | 2 | 310 | el_dispatch::dynamic_dispatcher > el_ex_instance::instance_for > el_ex_instance::instantiate > el_ex_instance::fill_all > el_ex_instance::fill_instance > el_ex_instance::lower_tv_blocks > el_dispatch::select > el_dispatch::dynamic_dispatcher |
| 113 | `el_convert.loft` | 2 | 7 | el_convert::convert_store > el_ex_closure::tuple_declared > el_ex_base::stored > el_convert::convert_store |
| 112 | `el_ex_append.loft` | 12 | 310 | el_ex_append::chain_built_in_field > el_ex_object::field_vector > el_ex_object::field_vector_inner > el_ex_into::fields_at > el_ex_into::fields_at_inner > el_ex_append::chain_built_in_field |
| 111 | `el_ex_instance.loft` | 12 | 310 | el_ex_instance::lower_tv_blocks > el_ex_generic::instantiate_template_lambda > el_ex_instance::fill_instance > el_ex_instance::lower_tv_blocks |
| 101 | `el_ex_link.loft` | 1 | 310 | el_ex_link::amp_decl_rhs > el_ex_vector::unary > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_place::amp_declaration > el_ex_link::amp_decl_rhs |
| 99 | `el_ex_generic.loft` | 7 | 310 | el_ex_generic::instantiate_template_lambda > el_ex_instance::fill_instance > el_ex_instance::lower_tv_blocks > el_ex_generic::instantiate_template_lambda |
| 96 | `el_ex_bind.loft` | 2 | 310 | el_ex_bind::const_declaration > el_ex_assign::declaration_noted > el_ex_place::declaration > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_bind::const_declaration |
| 84 | `el_ex_cast.loft` | 10 | 310 | el_ex_cast::cast_expr > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_cast::cast_expr |
| 84 | `el_ex_if.loft` | 2 | 310 | el_ex_if::if_expr_inner > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_if::if_expr > el_ex_if::if_expr_inner |
| 83 | `el_ex_binary.loft` | 6 | 310, 7 | el_ex_binary::binary > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_binary::binary |
| 75 | `el_def_fields.loft` | 3 | 310 | el_def_fields::hoisted_default > el_definitions::parse_function > el_def_fields::hoisted_default |
| 73 | `el_par.loft` | 2 | 310 | el_par::expand_deferred_par > el_ex_instance::instance_for > el_ex_instance::instantiate > el_ex_instance::fill_all > el_ex_instance::fill_instance > el_par::expand_deferred_par |
| 62 | `el_def_package.loft` | 6 | 9 | el_def_package::load_library_labeled > el_definitions::elab_file > el_def_package::use_region > el_def_package::use_decl > el_def_package::load_library_labeled |
| 61 | `el_ex_format.loft` | 10 | 310 | el_ex_format::string_expression > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_format::string_expression |
| 55 | `el_ex_operator.loft` | 8 | 310, 7 | el_ex_operator::tuple_not_null > el_convert::convert_admitting > el_convert::convert_store > el_truth::presence > el_ex_binary::present_check > el_ex_operator::tuple_not_null |
| 48 | `el_ex_builtin.loft` | 1 | 310 | el_ex_builtin::intrinsic > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_builtin::intrinsic |
| 47 | `el_ex_for.loft` | 7 | 310 | el_ex_for::loop_filter > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_place::declaration > el_ex_loop::comprehension_into > el_ex_for::loop_filter |
| 47 | `el_ex_iter_attr.loft` | 2 | 310 | el_ex_iter_attr::eval_remove > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_null::var_attr > el_ex_iter_attr::eval_remove |
| 46 | `el_cell.loft` | 3 | 310 | el_cell::assign_place > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_place::declaration > el_cell::declared_assign > el_cell::assign_place |
| 34 | `el_ex_store.loft` | 2 | 310 | el_ex_store::store_else > el_ex_assign::parse_block > el_ex_assign::block_body > el_ex_store::statement > el_ex_store::store_else |
| 32 | `el_ex_proof.loft` | 2 | 310 | el_ex_proof::parse_as_at > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_proof::update_base > el_ex_proof::parse_as_at |
| 28 | `el_ex_assign_link.loft` | 7 | 310 | el_ex_assign_link::assign_amp_vec_write > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_assign::assignment > el_ex_assign::assignment_at > el_ex_assign::assignment_inner > el_ex_assign_link::assign_amp_vec_write |
| 17 | `el_group.loft` | 1 | 310 | el_group::null_elem_default > el_ex_object::object_expr > el_ex_object::literal_instance > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_place::declaration > el_cell::declared_assign > el_cell::assign_place > el_ex_place::place_assignment > el_ex_place::place_assignment_inner > el_ex_place::place_assignment_to > el_group::null_elem_default |
| 16 | `el_ex_key_range.loft` | 6 | 310 | el_ex_key_range::key_whole > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_place::declaration > el_ex_loop::comprehension_into > el_ex_key_range::key_whole |
| 16 | `el_ex_parallel.loft` | 1 | 310 | el_ex_parallel::parallel_expr > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_parallel::parallel_expr |
| 14 | `el_ex_chain.loft` | 4 | 310 | el_ex_chain::filter_call > el_ex_chain::collect_stage > el_ex_loop::comprehension_value > el_ex_loop::comprehension_into > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_member::call_expression > el_ex_member::call_expression_inner > el_ex_chain::filter_call |
| 14 | `el_ex_slot.loft` | 2 | 310, 2 | el_ex_slot::read_through_tag > el_ex_return::tag_leaves > el_ex_slot::read_through_tag |
| 12 | `el_compare.loft` | 3 | 310 | el_compare::elem > el_ex_operator::builtin_op > el_ex_operator::operator_read > el_ex_operator::compare_or_call > el_compare::tuple_compare > el_compare::lex_compare > el_compare::elem |
| 10 | `el_ex_subpattern.loft` | 10 | 310 | el_ex_subpattern::record_alternatives > el_ex_pattern::value_alt > el_ex_subpattern::sub_pattern > el_ex_subpattern::record_alternatives |
| 8 | `el_auto_use.loft` | 2 | 9 | el_auto_use::reach > el_def_package::reach_by_name > el_def_package::load_library > el_def_package::load_library_labeled > el_definitions::elab_file > el_def_package::use_region > el_auto_use::reach |
| 7 | `el_fitted_functions.loft` | 1 | 310 | el_fitted_functions::fitted_function > el_definitions::parse_function > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_name::name_expression > el_ex_name::global_name > el_fitted_functions::fitted_function |
| 5 | `el_held_defaults.loft` | 1 | 310 | el_held_defaults::fill > el_ex_call::omitted_argument > el_ex_call::call_args > el_ex_call::call_args_at > el_ex_vector::keyed_literal > el_ex_vector::keyed_items > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_member::call_expression > el_ex_member::call_expression_inner > el_ex_member::call_ref > el_ex_member::call_ref_at > el_held_defaults::fill |
| 4 | `el_ex_absent.loft` | 3 | 310 | el_ex_absent::member_pushes > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_assign::assignment > el_ex_assign::assignment_at > el_ex_assign::assignment_inner > el_ex_absent::member_pushes |
| 2 | `el_ex_named.loft` | 1 | 310 | el_ex_named::place > el_ex_member::fill_named_gap > el_ex_call::call_args > el_ex_call::call_args_at > el_ex_vector::keyed_literal > el_ex_vector::keyed_items > el_ex_assign::expression > el_ex_assign::expression_node > el_ex_member::call_expression > el_ex_member::call_expression_inner > el_ex_named::place |
| 1 | `el_truth.loft` | 1 | 7 | el_truth::presence > el_ex_binary::present_check > el_convert::convert_admitting > el_convert::convert_store > el_truth::presence |
