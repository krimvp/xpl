//! The cases of `packages/cli/test/draft.test.ts`, `draft-path.test.ts` and `draft-architecture.test.ts` that run
//! `xpl draft` (and `xpl apply`, `xpl lint` on its patch). They wait for the command; `tests/draft_golden.rs` compares
//! the draft engine with TypeScript meanwhile. The direct calls are in `tests/draft.rs` and `tests/outside.rs`.

/// `packages/cli/test/draft.test.ts`
mod draft {
    /// records the reader and question in the patch without writing the explainer
    #[test]
    #[ignore = "needs xpl draft"]
    fn records_the_reader_and_question_in_the_patch_without_writing_the_explainer() {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// draft repo: a system map, then the inside of the service: 4-8 boxes, every box visited by the tour
    #[test]
    #[ignore = "needs xpl draft"]
    fn draft_repo_a_system_map_then_the_inside_of_the_service_4_8_boxes_every_box_visited_by_the_tour(
    ) {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// draft path: the calls of the entry in source order, one tour step each after the big picture
    #[test]
    #[ignore = "needs xpl draft"]
    fn draft_path_the_calls_of_the_entry_in_source_order_one_tour_step_each_after_the_big_picture()
    {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// draft change without a change record names xpl change
    #[test]
    #[ignore = "needs xpl draft"]
    fn draft_change_without_a_change_record_names_xpl_change() {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// usage errors: an unknown kind, a missing or extra entry, an entry that is not a symbol
    #[test]
    #[ignore = "needs xpl draft"]
    fn usage_errors_an_unknown_kind_a_missing_or_extra_entry_an_entry_that_is_not_a_symbol() {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// prints the patch on stdout and the summary on stderr
    #[test]
    #[ignore = "needs xpl draft"]
    fn prints_the_patch_on_stdout_and_the_summary_on_stderr() {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// a second draft takes new ids and leaves what the explainer explains alone
    #[test]
    #[ignore = "needs xpl draft"]
    fn a_second_draft_takes_new_ids_and_leaves_what_the_explainer_explains_alone() {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// builds repository levels from an eligible Java source file
    #[test]
    #[ignore = "needs xpl draft"]
    fn builds_repository_levels_from_an_eligible_java_source_file() {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// keeps the empty-code diagnostic for test-only Java files
    #[test]
    #[ignore = "needs xpl draft"]
    fn keeps_the_empty_code_diagnostic_for_test_only_java_files() {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// applies as it is, validates, lints only todo-left, and anchors every changed file
    #[test]
    #[ignore = "needs xpl draft"]
    fn applies_as_it_is_validates_lints_only_todo_left_and_anchors_every_changed_file() {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// the map: changed symbols, their caller outside tests, one box for the tests
    #[test]
    #[ignore = "needs xpl draft"]
    fn the_map_changed_symbols_their_caller_outside_tests_one_box_for_the_tests() {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// the tour in review order: users, entry, pieces in call order, other files, tests, risks
    #[test]
    #[ignore = "needs xpl draft"]
    fn the_tour_in_review_order_users_entry_pieces_in_call_order_other_files_tests_risks() {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// share one group box and one tour step
    #[test]
    #[ignore = "needs xpl draft"]
    fn share_one_group_box_and_one_tour_step() {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// the entry step shows the changed public method and asks who calls it
    #[test]
    #[ignore = "needs xpl draft"]
    fn the_entry_step_shows_the_changed_public_method_and_asks_who_calls_it() {
        todo!("port from packages/cli/test/draft.test.ts")
    }

    /// a type test is a test, and code that only names a type is no caller
    #[test]
    #[ignore = "needs xpl draft"]
    fn a_type_test_is_a_test_and_code_that_only_names_a_type_is_no_caller() {
        todo!("port from packages/cli/test/draft.test.ts")
    }
}

/// `packages/cli/test/draft-path.test.ts`
mod draft_path {
    /// draws the recursion as a call to itself, and leaves out a type conversion and a one-line helper
    #[test]
    #[ignore = "needs xpl draft"]
    fn draws_the_recursion_as_a_call_to_itself_and_leaves_out_a_type_conversion_and_a_one_line_helper(
    ) {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// leaves out data built from a class with no constructor
    #[test]
    #[ignore = "needs xpl draft"]
    fn leaves_out_data_built_from_a_class_with_no_constructor() {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// labels the outer call with its own arguments, brackets balanced
    #[test]
    #[ignore = "needs xpl draft"]
    fn labels_the_outer_call_with_its_own_arguments_brackets_balanced() {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// cuts long arguments to their names and the names of the calls in them
    #[test]
    #[ignore = "needs xpl draft"]
    fn cuts_long_arguments_to_their_names_and_the_names_of_the_calls_in_them() {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// says which calls it left out when none is worth drawing
    #[test]
    #[ignore = "needs xpl draft"]
    fn says_which_calls_it_left_out_when_none_is_worth_drawing() {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// draws a helper again where the main path calls it, and skips a one-line check that calls a one-line check
    #[test]
    #[ignore = "needs xpl draft"]
    fn draws_a_helper_again_where_the_main_path_calls_it_and_skips_a_one_line_check_that_calls_a_one_line_check(
    ) {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// starts at the base that defines it, says so, and sends self calls where the method order finds them
    #[test]
    #[ignore = "needs xpl draft"]
    fn starts_at_the_base_that_defines_it_says_so_and_sends_self_calls_where_the_method_order_finds_them(
    ) {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// an unknown method of a class fails and says how to list the symbols of the file
    #[test]
    #[ignore = "needs xpl draft"]
    fn an_unknown_method_of_a_class_fails_and_says_how_to_list_the_symbols_of_the_file() {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// draws one sequence per entry and walks them in one tour
    #[test]
    #[ignore = "needs xpl draft"]
    fn draws_one_sequence_per_entry_and_walks_them_in_one_tour() {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// keeps the calls that reach the most code, and lists what it left out
    #[test]
    #[ignore = "needs xpl draft"]
    fn keeps_the_calls_that_reach_the_most_code_and_lists_what_it_left_out() {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// gives own methods lifelines while they fit, then folds the rest into one lifeline of the class
    #[test]
    #[ignore = "needs xpl draft"]
    fn gives_own_methods_lifelines_while_they_fit_then_folds_the_rest_into_one_lifeline_of_the_class(
    ) {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// frames the calls of a loop and of each branch, an if that leaves early as an alt with the rest as its else, and gives a two-way branch one tour step
    #[test]
    #[ignore = "needs xpl draft"]
    fn frames_the_calls_of_a_loop_and_of_each_branch_an_if_that_leaves_early_as_an_alt_with_the_rest_as_its_else_and_gives_a_two_way_branch_one_tour_step(
    ) {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// a Go call that computes its branch's condition runs before the frame, an early exit is an alt, and a branch with no drawn call has none
    #[test]
    #[ignore = "needs xpl draft"]
    fn a_go_call_that_computes_its_branch_s_condition_runs_before_the_frame_an_early_exit_is_an_alt_and_a_branch_with_no_drawn_call_has_none(
    ) {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// an if, elif and else with a call in each is one alt frame with three arms
    #[test]
    #[ignore = "needs xpl draft"]
    fn an_if_elif_and_else_with_a_call_in_each_is_one_alt_frame_with_three_arms() {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// the file map draws the call from the runner to the queue, not only the queue implementing the runner's interface
    #[test]
    #[ignore = "needs xpl draft"]
    fn the_file_map_draws_the_call_from_the_runner_to_the_queue_not_only_the_queue_implementing_the_runner_s_interface(
    ) {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// every sentence of a note that speaks to the author is a TODO, so lint stops it from reaching a reader
    #[test]
    #[ignore = "needs xpl draft"]
    fn every_sentence_of_a_note_that_speaks_to_the_author_is_a_todo_so_lint_stops_it_from_reaching_a_reader(
    ) {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// code changed after `xpl index`: says to index and resolve, not that the draft has a bug
    #[test]
    #[ignore = "needs xpl draft"]
    fn code_changed_after_xpl_index_says_to_index_and_resolve_not_that_the_draft_has_a_bug() {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// draws the calls of the function it forwards to, after the forwarding call
    #[test]
    #[ignore = "needs xpl draft"]
    fn draws_the_calls_of_the_function_it_forwards_to_after_the_forwarding_call() {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// follows a chain of forwards
    #[test]
    #[ignore = "needs xpl draft"]
    fn follows_a_chain_of_forwards() {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// stops after three forwards, and says where to draft from
    #[test]
    #[ignore = "needs xpl draft"]
    fn stops_after_three_forwards_and_says_where_to_draft_from() {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }

    /// stops on a cycle of forwards
    #[test]
    #[ignore = "needs xpl draft"]
    fn stops_on_a_cycle_of_forwards() {
        todo!("port from packages/cli/test/draft-path.test.ts")
    }
}

/// `packages/cli/test/draft-architecture.test.ts`
mod draft_architecture {
    /// shows Spring clients and PostgreSQL from Java imports
    #[test]
    #[ignore = "needs xpl draft"]
    fn shows_spring_clients_and_postgresql_from_java_imports() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// says in a singular sentence that one outside system is only imported off the map
    #[test]
    #[ignore = "needs xpl draft"]
    fn says_in_a_singular_sentence_that_one_outside_system_is_only_imported_off_the_map() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// asks whether an imported integration is on the default path in the saved patch
    #[test]
    #[ignore = "needs xpl draft"]
    fn asks_whether_an_imported_integration_is_on_the_default_path_in_the_saved_patch() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// treats a declared framework as the system and does not infer a terminal user from a helper import
    #[test]
    #[ignore = "needs xpl draft"]
    fn treats_a_declared_framework_as_the_system_and_does_not_infer_a_terminal_user_from_a_helper_import(
    ) {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// draws the system map, the inside of the service, and an arrow from each part to what it uses
    #[test]
    #[ignore = "needs xpl draft"]
    fn draws_the_system_map_the_inside_of_the_service_and_an_arrow_from_each_part_to_what_it_uses()
    {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// adds who starts it at its main function and the settings file it loads, each anchored
    #[test]
    #[ignore = "needs xpl draft"]
    fn adds_who_starts_it_at_its_main_function_and_the_settings_file_it_loads_each_anchored() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// two parts that each load their own settings file: each arrow ends on a file the box anchors
    #[test]
    #[ignore = "needs xpl draft"]
    fn two_parts_that_each_load_their_own_settings_file_each_arrow_ends_on_a_file_the_box_anchors()
    {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// a Go server on net/http gets Clients at its ListenAndServe call, not an Operator
    #[test]
    #[ignore = "needs xpl draft"]
    fn a_go_server_on_net_http_gets_clients_at_its_listenandserve_call_not_an_operator() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// a Node server on node:http and a Python one on http.server count as servers too
    #[test]
    #[ignore = "needs xpl draft"]
    fn a_node_server_on_node_http_and_a_python_one_on_http_server_count_as_servers_too() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// a net/http import without a server start is a client: the Operator stays
    #[test]
    #[ignore = "needs xpl draft"]
    fn a_net_http_import_without_a_server_start_is_a_client_the_operator_stays() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// Go: a settings file named by a literal path, part steps at the functions other parts call, room for the path
    #[test]
    #[ignore = "needs xpl draft"]
    fn go_a_settings_file_named_by_a_literal_path_part_steps_at_the_functions_other_parts_call_room_for_the_path(
    ) {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// finds Java's main method on its class
    #[test]
    #[ignore = "needs xpl draft"]
    fn finds_java_s_main_method_on_its_class() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// several programs under cmd/: an arrow from the Operator to each, and the shared code on their maps
    #[test]
    #[ignore = "needs xpl draft"]
    fn several_programs_under_cmd_an_arrow_from_the_operator_to_each_and_the_shared_code_on_their_maps(
    ) {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// gives each service a box that opens its own map
    #[test]
    #[ignore = "needs xpl draft"]
    fn gives_each_service_a_box_that_opens_its_own_map() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// draws Your app calling it, and no outside system from doc comments, type tests or itself
    #[test]
    #[ignore = "needs xpl draft"]
    fn draws_your_app_calling_it_and_no_outside_system_from_doc_comments_type_tests_or_itself() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// a bin built to dist/ starts at its source, and its user is at the terminal
    #[test]
    #[ignore = "needs xpl draft"]
    fn a_bin_built_to_dist_starts_at_its_source_and_its_user_is_at_the_terminal() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// a package's main file that hands on to another file starts at that file's function, not a helper
    #[test]
    #[ignore = "needs xpl draft"]
    fn a_package_s_main_file_that_hands_on_to_another_file_starts_at_that_file_s_function_not_a_helper(
    ) {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// is one project whose parts include the programs, when they hold less than half of the code
    #[test]
    #[ignore = "needs xpl draft"]
    fn is_one_project_whose_parts_include_the_programs_when_they_hold_less_than_half_of_the_code() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// a pnpm workspace's packages are one box each, and benchmarks and fixtures are no part
    #[test]
    #[ignore = "needs xpl draft"]
    fn a_pnpm_workspace_s_packages_are_one_box_each_and_benchmarks_and_fixtures_are_no_part() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// playgrounds, project templates, demos and sandboxes take no box, and a note says so
    #[test]
    #[ignore = "needs xpl draft"]
    fn playgrounds_project_templates_demos_and_sandboxes_take_no_box_and_a_note_says_so() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// a folder with most of the code is opened, whatever is around it
    #[test]
    #[ignore = "needs xpl draft"]
    fn a_folder_with_most_of_the_code_is_opened_whatever_is_around_it() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// drafts Rust code into a repository map labeled Rust
    #[test]
    #[ignore = "needs xpl draft"]
    fn drafts_rust_code_into_a_repository_map_labeled_rust() {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }

    /// Ruby has no references: the draft does not send the author to `xpl draft path`, which says why it cannot draw
    #[test]
    #[ignore = "needs xpl draft"]
    fn ruby_has_no_references_the_draft_does_not_send_the_author_to_xpl_draft_path_which_says_why_it_cannot_draw(
    ) {
        todo!("port from packages/cli/test/draft-architecture.test.ts")
    }
}
