+++
id = "chrysopoet/belljar/as6z"
area = "interfaces"
needs = ["chrysopoet/belljar/4bc4", "chrysopoet/belljar/x397", "chrysopoet/belljar/2qux", "chrysopoet/belljar/rncn", "chrysopoet/belljar/jup3", "chrysopoet/belljar/zyq4"]

[[claim]]
id = "c1"
text = "A position-independent program is placed at the start of program memory, and a fixed program at its own addresses"
check = "test crates/belljar-linux/src/elf.rs::a_position_independent_program_starts_at_the_memorys_start"

[[claim]]
id = "c2"
text = "A static program is placed where its segments say"
check = "test crates/belljar-linux/src/elf.rs::a_static_program_is_placed_where_it_says"

[[claim]]
id = "c3"
text = "A dynamic program's interpreter is placed after it"
check = "test crates/belljar-linux/src/elf.rs::a_dynamic_program_gets_its_interpreter_after_it"

[[claim]]
id = "c4"
text = "A dynamic program runs through its interpreter, which is told the auxiliary vector, and the program then runs"
check = "test crates/belljar-hvf/tests/dynamic.rs::a_program_with_an_interpreter_runs_through_it"

[[claim]]
id = "c5"
text = "A program whose interpreter the image lacks is refused, naming the interpreter's path"
check = "test crates/belljar-hvf/tests/dynamic.rs::an_interpreter_the_image_lacks_is_refused_by_name"

[[claim]]
id = "c6"
text = "A position-independent program with no interpreter runs and is told no base address"
check = "test crates/belljar-hvf/tests/dynamic.rs::a_position_independent_program_without_an_interpreter_runs_where_it_is_placed"

[[claim]]
id = "c7"
text = "A file that is not an aarch64 program is refused with the not-aarch64 error before the image maps"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_program_that_is_not_static_aarch64_is_refused_before_mapping"

[[claim]]
id = "c8"
text = "Damaged program files are loaded or refused and never panic"
check = "test crates/belljar-linux/src/elf.rs::mutated_files_never_panic"

[[claim]]
id = "c9"
text = "The stack holds argc, argv, envp and the auxiliary vector"
check = "test crates/belljar-linux/src/elf.rs::the_stack_holds_argc_argv_envp_and_the_auxiliary_vector"

[[claim]]
id = "c10"
text = "The process is process 1 of user 0 with an 8 MiB stack limit, a fixed machine name, and no change to limits is allowed"
check = "test crates/belljar-linux/tests/answers.rs::the_process_is_one_process_of_uid_0_with_fixed_limits_and_name"

[[claim]]
id = "c11"
text = "A signal handler is accepted and the old one reads back as the default"
check = "test crates/belljar-linux/tests/answers.rs::a_signal_handler_is_accepted_and_the_old_one_reads_as_the_default"

[[claim]]
id = "c12"
text = "The clocks count real time and monotonic time from the world's start, and an unknown clock is EINVAL"
check = "test crates/belljar-linux/tests/answers.rs::the_clocks_count_from_the_worlds_start"

[[claim]]
id = "c13"
text = "The null, zero, full and random devices answer as Linux does, and random bytes come from the host"
check = "test crates/belljar-linux/tests/answers.rs::the_devices_answer_as_linux_does_and_random_bytes_come_from_the_host"

[[claim]]
id = "c14"
text = "A standard stream is a pipe, the working folder is the root, and getcwd writes /"
check = "test crates/belljar-linux/tests/answers.rs::the_standard_streams_are_pipes_and_the_working_folder_is_the_root"

[[claim]]
id = "c15"
text = "faccessat answers by mode and refuses a write to a sealed world"
check = "test crates/belljar-linux/tests/answers.rs::faccessat_says_whether_a_path_exists_and_refuses_a_write_to_a_sealed_world"

[[claim]]
id = "c16"
text = "statfs and the extended attributes answer as a read-only system with no attributes"
check = "test crates/belljar-linux/tests/answers.rs::statfs_and_the_extended_attributes_of_a_sealed_world"

[[claim]]
id = "c17"
text = "fcntl reports flags, duplicates, grants every lock with none held, and fadvise is accepted on a file and ESPIPE on a stream"
check = "test crates/belljar-linux/tests/answers.rs::fcntl_reports_flags_duplicates_image_files_and_grants_every_lock"

[[claim]]
id = "c18"
text = "statx gives what newfstatat gives"
check = "test crates/belljar-linux/tests/answers.rs::statx_gives_what_newfstatat_gives"

[[claim]]
id = "c19"
text = "ioctl on a device descriptor is ENOTTY"
check = "test crates/belljar-linux/tests/devices.rs::a_device_on_descriptor_0_does_not_take_the_calls_that_start_with_an_address"

[[claim]]
id = "c20"
text = "socket is refused with EACCES"
check = "test crates/belljar-linux/tests/pipes.rs::socketpair_checks_its_arguments_and_gives_its_flags"

[[claim]]
id = "c21"
text = "Every protection combination is accepted and none is refused as unsupported"
check = "test crates/belljar-linux/src/heap.rs::every_protection_is_accepted_and_none_is_refused_as_unsupported"

[[claim]]
id = "c22"
text = "mprotect and munmap act on the loaded segments below the base"
check = "test crates/belljar-linux/src/heap.rs::the_loaded_segments_below_the_base_take_mprotect_and_munmap"

[[claim]]
id = "c23"
text = "A fixed mapping of an image file is the file's own address or, elsewhere, the image's pages named at the address asked (ADR tu5k), a fixed mapping in the arena is a copy, and NOREPLACE over pages in use is EEXIST"
check = "test crates/belljar-linux/tests/filemap.rs::a_loaders_fixed_and_runnable_mappings"

[[claim]]
id = "c24"
text = "execve replaces the running program with one written to the layer, with its arguments and environment"
check = "test crates/belljar-linux/tests/exec.rs::a_program_written_to_the_layer_replaces_the_one_running"

[[claim]]
id = "c25"
text = "A dynamic program gets its interpreter from the layer"
check = "test crates/belljar-linux/tests/exec.rs::a_dynamic_program_gets_its_interpreter_from_the_layer"

[[claim]]
id = "c26"
text = "A script runs through its interpreter with Linux's arguments"
check = "test crates/belljar-linux/tests/exec.rs::a_script_runs_through_its_interpreter_with_linuxs_arguments"

[[claim]]
id = "c27"
text = "A chain of five scripts is ELOOP"
check = "test crates/belljar-linux/tests/exec.rs::a_chain_of_five_scripts_is_a_loop"

[[claim]]
id = "c28"
text = "Each refusal (EACCES, ENOENT, ENOEXEC, E2BIG, EFAULT) leaves the old program as it was"
check = "test crates/belljar-linux/tests/exec.rs::every_refusal_leaves_the_old_program_as_it_was"

[[claim]]
id = "c29"
text = "A process with threads gets EAGAIN from execve"
check = "test crates/belljar-linux/tests/exec.rs::a_process_with_threads_cannot_execve_yet"

[[claim]]
id = "c30"
text = "The close-on-exec mark is kept, set and cleared through F_GETFD and F_SETFD"
check = "test crates/belljar-linux/tests/exec.rs::the_close_on_exec_mark_is_kept_set_and_cleared"

[[claim]]
id = "c31"
text = "A duplicate takes the close-on-exec mark its call asks for"
check = "test crates/belljar-linux/tests/exec.rs::a_duplicate_takes_the_mark_its_call_asks_for"

[[claim]]
id = "c32"
text = "The execve auxiliary vector's AT_EXECFN names the program's path, not argv[0]"
check = "test crates/belljar-linux/src/elf.rs::the_stack_holds_argc_argv_envp_and_the_auxiliary_vector"

[[claim]]
id = "c33"
text = "The process's user and group are root, real and effective"
check = "test crates/belljar-linux/tests/answers.rs::getresuid_and_getresgid_say_root"

[[claim]]
id = "c34"
text = "getpgid and getsid answer 1 for the process and ESRCH for another, and getpeername of an open non-socket is ENOTSOCK"
check = "test crates/belljar-linux/tests/answers.rs::the_process_leads_its_group_and_session"

[[claim]]
id = "c35"
text = "A program replaces itself with one from the image with every register clear"
check = "test crates/belljar-hvf/tests/exec.rs::a_program_replaces_itself_with_one_from_the_image"

[[claim]]
id = "c36"
text = "A refused execve is an errno and the program goes on"
check = "test crates/belljar-hvf/tests/exec.rs::a_refused_execve_is_an_errno_and_the_program_goes_on"

[[claim]]
id = "c37"
text = "A long chain of replacements, which reuses memory blocks, runs to its end"
check = "test crates/belljar-hvf/tests/exec.rs::a_chain_of_replacements_runs_to_its_end"

[[claim]]
id = "c38"
text = "A vfork child runs in its parent's space with its own PID until execve gives it a space, and then the parent gets the child's PID"
check = "test crates/belljar-linux/tests/processes.rs::a_vfork_child_runs_in_its_parents_space_until_execve_gives_it_its_own"

[[claim]]
id = "c39"
text = "A child that ends is reaped with its status, WNOHANG answers 0 while it runs, and its space goes when it is reaped"
check = "test crates/belljar-linux/tests/processes.rs::a_child_that_ends_is_reaped_with_its_status_and_its_space_goes"

[[claim]]
id = "c40"
text = "A child that ends before execve releases its parent and keeps the parent's space"
check = "test crates/belljar-linux/tests/processes.rs::a_child_that_ends_before_execve_releases_its_parent_and_keeps_the_space"

[[claim]]
id = "c41"
text = "A child's descriptors name its parent's descriptions, and closing them leaves the parent's open"
check = "test crates/belljar-linux/tests/processes.rs::a_childs_descriptors_name_its_parents_descriptions"

[[claim]]
id = "c42"
text = "A child's other threads are stopped at its end"
check = "test crates/belljar-linux/tests/processes.rs::a_process_whose_threads_run_stops_them_at_its_end"

[[claim]]
id = "c43"
text = "The last thread of a child ends the child, and the first process's end ends the world"
check = "test crates/belljar-linux/tests/processes.rs::the_last_thread_of_a_child_ends_the_child_and_pid_1s_ends_the_world"

[[claim]]
id = "c44"
text = "A process table that is full refuses a new process with EAGAIN, and reaping one frees its place"
check = "test crates/belljar-linux/tests/processes.rs::a_world_has_64_processes"

[[claim]]
id = "c45"
text = "wait4 is ECHILD with no child and EINVAL for an unknown option, and a clone with CLONE_VFORK but no CLONE_VM is ENOSYS"
check = "test crates/belljar-linux/tests/processes.rs::what_is_not_a_vfork_or_a_wait_linux_answers_is_refused"

[[claim]]
id = "c46"
text = "A child that fails to start is undone"
check = "test crates/belljar-linux/tests/processes.rs::a_child_that_fails_to_start_is_undone"

[[claim]]
id = "c47"
text = "Each gibibyte of the pool is mapped for the sentry alone"
check = "test crates/belljar-hvf/src/layout.rs::the_physmap_maps_each_gib_of_the_pool_for_the_sentry_alone"

[[claim]]
id = "c48"
text = "Translation follows the address space of the vCPU that asked"
check = "test crates/belljar-hvf/src/layout.rs::translation_follows_the_space_of_the_vcpu_that_asked"

[[claim]]
id = "c49"
text = "Children run at once and are reaped in any order"
check = "test crates/belljar-hvf/tests/processes.rs::children_run_at_once_and_are_reaped_in_any_order"

[[claim]]
id = "c50"
text = "A child shares its parent's memory until execve, then has its own"
check = "test crates/belljar-hvf/tests/processes.rs::the_child_shares_its_parents_memory_until_execve_and_then_has_its_own"

[[claim]]
id = "c51"
text = "A child's threads that are running are stopped at its end, in the program and in a wait"
check = "test crates/belljar-hvf/tests/processes.rs::a_child_that_ends_stops_its_threads_in_the_program_and_in_a_wait"

[[claim]]
id = "c52"
text = "Processes waiting on the same address do not wake each other"
check = "test crates/belljar-hvf/tests/processes.rs::processes_waiting_on_the_same_address_do_not_wake_each_other"

[[claim]]
id = "c53"
text = "Many children in turn leave no space behind"
check = "test crates/belljar-hvf/tests/processes.rs::many_children_in_turn_leave_no_space_behind"

[[claim]]
id = "c54"
text = "clone without CLONE_VM starts a child with a copy of the parent's memory, and the parent is answered the child's PID without waiting"
check = "test crates/belljar-linux/tests/processes.rs::a_fork_child_has_a_copy_of_its_parents_space_and_the_parent_goes_on"

[[claim]]
id = "c55"
text = "A forked child has one thread, the one that forked, and a copy of the descriptors"
check = "test crates/belljar-linux/tests/processes.rs::a_fork_child_has_one_thread_and_a_copy_of_the_descriptors"

[[claim]]
id = "c56"
text = "glibc's fork writes the child's ID word in the child's memory and the parent's in the parent's"
check = "test crates/belljar-linux/tests/processes.rs::glibcs_fork_writes_the_child_id_word_in_the_child_and_the_parent_one_in_the_parent"

[[claim]]
id = "c57"
text = "A forked child that ends is reaped and its space goes"
check = "test crates/belljar-linux/tests/processes.rs::a_fork_child_that_ends_is_reaped_and_its_space_goes"

[[claim]]
id = "c58"
text = "execve in a forked child keeps its space and makes no third space"
check = "test crates/belljar-linux/tests/processes.rs::a_fork_child_keeps_its_space_through_execve"

[[claim]]
id = "c59"
text = "A fork with flags it does not carry is ENOSYS, and an unaligned stack is EINVAL"
check = "test crates/belljar-linux/tests/processes.rs::what_a_fork_is_refused_for"

[[claim]]
id = "c60"
text = "A fork with no process or no space left is EAGAIN and leaves nothing behind"
check = "test crates/belljar-linux/tests/processes.rs::a_fork_with_no_process_or_no_space_left_is_refused_and_leaves_nothing"

[[claim]]
id = "c61"
text = "A fork that fails to start is undone with its space"
check = "test crates/belljar-linux/tests/processes.rs::a_fork_child_that_fails_to_start_is_undone_with_its_space"

[[claim]]
id = "c62"
text = "A shared block is free only when its last holder lets go"
check = "test crates/belljar-linux/src/pool.rs::a_shared_block_is_free_when_its_last_holder_lets_go"

[[claim]]
id = "c63"
text = "A block shared by a fork is read but never written by the host"
check = "test crates/belljar-hvf/src/layout.rs::a_block_a_fork_shares_is_read_but_never_written_by_the_host"

[[claim]]
id = "c64"
text = "A write by a forked process copies the whole block and the other process keeps its bytes"
check = "test crates/belljar-hvf/tests/copies.rs::a_forks_write_copies_the_whole_block"

[[claim]]
id = "c65"
text = "Forked processes each see only their own writes, and a grandchild sees its parent's writes but not its grandparent's later ones"
check = "test crates/belljar-hvf/tests/fork.rs::a_child_and_its_parent_each_see_only_their_own_writes"

[[claim]]
id = "c66"
text = "Eight children writing the same blocks each see none of the others' writes"
check = "test crates/belljar-hvf/tests/fork.rs::many_children_write_the_same_blocks_and_none_sees_another"

[[claim]]
id = "c67"
text = "A forked child's own ID and its ID word are in its own memory only"
check = "test crates/belljar-hvf/tests/fork.rs::the_child_has_its_own_id_and_its_id_word_is_written_in_its_memory_alone"

[[claim]]
id = "c68"
text = "A fork that runs out of page tables is refused and the parent keeps writing"
check = "test crates/belljar-hvf/tests/fork.rs::a_fork_that_runs_out_of_tables_leaves_the_parent_as_it_was"

[[claim]]
id = "c69"
text = "The sentry's own reads into shared memory leave the other process alone"
check = "test crates/belljar-hvf/tests/fork.rs::the_sentrys_own_writes_into_shared_memory_leave_the_other_space_alone"

[[claim]]
id = "c70"
text = "A child never sees a counter that a thread of its parent changes"
check = "test crates/belljar-hvf/tests/fork.rs::a_child_does_not_see_the_writes_of_a_thread_its_parent_runs"

[[claim]]
id = "c71"
text = "A fork takes no block, and the first write after it takes one"
check = "test crates/belljar-hvf/tests/fork.rs::a_fork_costs_no_block_and_a_write_costs_one"

[[claim]]
id = "c72"
text = "A world runs 64 processes, refuses the next with EAGAIN, and takes another once one is reaped"
check = "test crates/belljar-linux/tests/processes.rs::a_world_has_64_processes"

[[claim]]
id = "c73"
text = "A world runs 63 children of one process, each in its own space after execve, and refuses a 64th"
check = "test crates/belljar-hvf/tests/processes.rs::a_world_holds_64_processes_and_refuses_the_next"

[[claim]]
id = "c74"
text = "A world asks for a space's records only once a fork makes a space of its own"
check = "test crates/belljar-linux/tests/processes.rs::a_world_asks_for_the_spaces_records_only_when_a_process_needs_a_space"

[[claim]]
id = "c75"
text = "A table of zeroes serves one sentry after another, with every descriptor free in each"
check = "test crates/belljar-linux/tests/limits.rs::a_table_of_zeroes_is_a_table_of_free_entries_for_one_sentry_after_another"

[[claim]]
id = "c76"
text = "The wait words lie after the clone frames and before the page tables, outside the program's memory"
check = "test crates/belljar-hvf/src/layout.rs::the_wait_words_lie_in_free_words_of_the_sentrys_block"

[[claim]]
id = "c77"
text = "A page table is taken as an address space only for a number from 1 to 64"
check = "test crates/belljar-hvf/src/layout.rs::only_a_table_in_range_with_an_asid_of_a_forked_space_is_one"

[[claim]]
id = "c78"
text = "A fork that runs out of page tables leaves its parent as it was"
check = "test crates/belljar-hvf/tests/fork.rs::a_fork_that_runs_out_of_tables_leaves_the_parent_as_it_was"

[[claim]]
id = "c79"
text = "The working folder starts at the root, follows chdir and .., and a refused chdir changes nothing"
check = "test crates/belljar-linux/tests/cwd.rs::the_working_folder_starts_at_the_root_and_follows_chdir"

[[claim]]
id = "c80"
text = "getcwd checks its buffer"
check = "test crates/belljar-linux/tests/cwd.rs::getcwd_checks_its_buffer"

[[claim]]
id = "c81"
text = "A relative path is resolved from the working folder"
check = "test crates/belljar-linux/tests/cwd.rs::a_relative_path_is_resolved_from_the_working_folder"

[[claim]]
id = "c82"
text = "A working folder in the image resolves while the layer has no change"
check = "test crates/belljar-linux/tests/cwd.rs::a_working_folder_of_the_image_resolves_while_the_layer_has_no_change"

[[claim]]
id = "c83"
text = "Changing folders 300 times takes no descriptor and one description at a time"
check = "test crates/belljar-linux/tests/cwd.rs::chdir_leaves_no_descriptor_and_a_description_per_working_folder_only"

[[claim]]
id = "c84"
text = "fchdir takes a folder descriptor and refuses the rest, and the folder keeps its description when the descriptor closes"
check = "test crates/belljar-linux/tests/cwd.rs::fchdir_takes_a_folder_descriptor_and_refuses_the_rest"

[[claim]]
id = "c85"
text = "A forked child has its parent's working folder and umask, and changes its own"
check = "test crates/belljar-linux/tests/cwd.rs::a_fork_child_has_its_parents_working_folder_and_umask_and_changes_its_own"

[[claim]]
id = "c86"
text = "A process that ends gives back its working folder"
check = "test crates/belljar-linux/tests/cwd.rs::a_process_that_ends_gives_back_its_working_folder"

[[claim]]
id = "c87"
text = "umask returns the old mask, keeps nine bits, and shapes the modes of new files"
check = "test crates/belljar-linux/tests/cwd.rs::umask_returns_the_old_mask_keeps_nine_bits_and_shapes_new_modes"

[[claim]]
id = "c88"
text = "execve finds a relative program from the working folder"
check = "test crates/belljar-linux/tests/cwd.rs::execve_finds_a_relative_program_from_the_working_folder"

[[claim]]
id = "c89"
text = "A sealed world has a working folder in the image and a umask"
check = "test crates/belljar-linux/tests/answers.rs::a_sealed_world_has_a_working_folder_in_the_image_and_a_umask"

[[claim]]
id = "c90"
text = "A working folder is inherited, changed by a child alone, and used by a relative execve"
check = "test crates/belljar-hvf/tests/fork.rs::a_working_folder_is_inherited_changed_by_a_child_alone_and_used_by_a_relative_execve"

[[claim]]
id = "c91"
text = "A child starts in its parent's group and session, and setsid gives it a new session and a group named by its own number"
check = "test crates/belljar-linux/tests/groups.rs::a_child_starts_in_its_parents_group_and_session_and_setsid_gives_it_its_own"

[[claim]]
id = "c92"
text = "A session leader cannot start another session or leave its group"
check = "test crates/belljar-linux/tests/groups.rs::a_child_starts_in_its_parents_group_and_session_and_setsid_gives_it_its_own"

[[claim]]
id = "c93"
text = "setpgid refuses a target that is not the caller or its child, and a child in another session, as Linux does"
check = "test crates/belljar-linux/tests/groups.rs::setpgid_moves_the_caller_or_its_child_into_a_group_of_its_session"

[[claim]]
id = "c94"
text = "A parent cannot move a child that has called execve, and the child may still move itself"
check = "test crates/belljar-linux/tests/groups.rs::a_child_that_has_called_execve_stays_in_its_group"

[[claim]]
id = "c95"
text = "kill and wait4 name a group: a signal reaches only the group's processes, and a wait reaps only the group's children"
check = "test crates/belljar-linux/tests/groups.rs::kill_and_wait4_name_a_group"

[[claim]]
id = "c96"
text = "PID 1 leads its group and session, getpgid and getsid refuse a number that names no process, and as a session leader it refuses setpgid and setsid with EPERM"
check = "test crates/belljar-linux/tests/answers.rs::the_process_leads_its_group_and_session"

[[claim]]
id = "c97"
text = "Forty rounds of a fork's block copies, made after the lock with a second thread alive, keep every byte"
check = "test crates/belljar-hvf/tests/copies.rs::a_forks_copies_after_the_lock_keep_every_byte"

[[claim]]
id = "c98"
text = "A table of zeroes holds only free entries, so each new world starts from a free table"
check = "test crates/belljar-linux/tests/limits.rs::a_table_of_zeroes_is_a_table_of_free_entries_for_one_sentry_after_another"

[[claim]]
id = "c99"
text = "The clear zeroes the sentry's block and each pool block the world used, and leaves a pool block it did not use"
check = "test crates/belljar-hvf/src/mac.rs::a_clear_zeroes_the_block_and_the_dirty_pool_blocks"

[[claim]]
id = "c100"
text = "A clear zeroes every held page of a range and brings in no other page"
check = "test crates/belljar-hvf/src/mac.rs::a_clear_zeroes_the_held_pages_and_faults_in_no_other"

[[claim]]
id = "c101"
text = "A world leaves no memory for the next one, which finds none of the writer's markers"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_world_leaves_no_memory_for_the_next_one"

[[claim]]
id = "c102"
text = "A record copied over a larger one behaves as its source, with the source's spans, break and count and no span of the old record left"
check = "test crates/belljar-linux/src/heap.rs::a_copy_over_a_larger_record_behaves_as_its_source"

[[claim]]
id = "c103"
text = "/proc/self/exe is the program execve loaded, cut to the buffer, with EINVAL for a size of 0 and EFAULT for a bad buffer"
check = "test crates/belljar-linux/tests/selfinfo.rs::proc_self_exe_is_the_path_of_the_program_execve_loaded"

[[claim]]
id = "c104"
text = "After a relative execve, /proc/self/exe is the path it loaded"
check = "test crates/belljar-linux/tests/selfinfo.rs::proc_self_exe_follows_a_relative_execve"

[[claim]]
id = "c105"
text = "Other paths under /proc are not links"
check = "test crates/belljar-linux/tests/selfinfo.rs::other_paths_of_proc_are_still_not_links"

[[claim]]
id = "c106"
text = "getrusage writes zeros for its three kinds and checks its arguments"
check = "test crates/belljar-linux/tests/selfinfo.rs::getrusage_gives_zeros_and_checks_its_arguments"

[[claim]]
id = "c107"
text = "A hard link to an existing file makes the new name a copy of its bytes, and one to a missing file is ENOENT and makes nothing"
check = "test crates/belljar-linux/tests/selfinfo.rs::a_hard_link_is_a_copy_and_a_missing_file_is_enoent"

[[claim]]
id = "c108"
text = "fchown accepts the owner every file has and refuses another owner"
check = "test crates/belljar-linux/tests/selfinfo.rs::fchown_accepts_the_owner_every_file_has_and_refuses_another"

[[claim]]
id = "c109"
text = "A sealed world refuses links and owner changes and answers getrusage"
check = "test crates/belljar-linux/tests/answers.rs::a_sealed_world_refuses_links_and_owners_and_answers_getrusage"

[[claim]]
id = "c110"
text = "A program run by execve reads its own path, and getrusage is zero"
check = "test crates/belljar-hvf/tests/fork.rs::a_program_run_by_execve_reads_its_own_path_and_getrusage_is_zero"

[[claim]]
id = "c111"
text = "A program is told the vCPU's features in AT_HWCAP and AT_HWCAP2 at its start and after execve"
check = "test crates/belljar-hvf/tests/exec.rs::a_program_is_told_the_vcpus_features_at_its_start_and_after_execve"

[[claim]]
id = "c112"
text = "The ID registers' fields give Linux's bits at their least values, and nothing below them"
check = "test crates/belljar-linux/src/caps.rs::fields_give_linux_bits_with_their_least_values"

[[claim]]
id = "c113"
text = "A feature that needs the kernel is never told, whatever the vCPU reports"
check = "test crates/belljar-linux/src/caps.rs::features_that_need_the_kernel_are_never_told"

[[claim]]
id = "c114"
text = "/proc/cpuinfo names the features told, in Linux's order"
check = "test crates/belljar-linux/src/procfs.rs::proc_cpuinfo_names_the_features_the_world_tells_of"

[[claim]]
id = "c115"
text = "A dynamic program whose PT_INTERP lies past its first 4 KiB runs through its interpreter"
check = "test crates/belljar-linux/tests/exec.rs::a_dynamic_program_whose_interpreter_path_is_past_its_head_runs"

[[claim]]
id = "c116"
text = "pidfd_open and pidfd_send_signal are ENOSYS, so a program goes on without process descriptors"
check = "test crates/belljar-linux/tests/answers.rs::the_process_is_one_process_of_uid_0_with_fixed_limits_and_name"

[[claim]]
id = "c117"
text = "linkat makes the new name a copy of a file of the image or the layer, a symlink as itself or followed, with its bytes and mode; a folder is EPERM, a name taken EEXIST, a missing file ENOENT, an unknown flag EINVAL"
check = "test crates/belljar-linux/tests/layer.rs::a_link_is_a_copy_of_what_the_old_name_names"

[[claim]]
id = "c118"
text = "A link whose copy a spill cuts short asks for the spill, and the call asked again goes on and copies every byte once"
check = "test crates/belljar-linux/tests/layer.rs::a_link_cut_short_by_a_spill_goes_on_when_asked_again"
+++
# Programs and processes in a world

## Context

A world runs real programs: `git`, `sh`, `cargo`, `rustc`, a linker, Node. They are dynamically linked against glibc or musl and start through the loader that `PT_INTERP` names. They start other programs, with `posix_spawn` (`clone(CLONE_VM | CLONE_VFORK | SIGCHLD)`, then `execve` in the child) or with a plain `fork`. `cargo` uses `fork`, because Rust's `Command` uses `posix_spawn` only when the command has no `pre_exec` hook and `cargo` sets one.

Facts that limit the design:

- A world is one VM, because Hypervisor.framework allows one VM per host process. Every process of a world runs in it, each in an address space of its own.
- The address space is 39 bits from `TTBR0_EL1`, and each level 1 entry covers 1 GiB. The ASID is the top byte of `TTBR0_EL1`, so it has 8 bits. Program memory (`PROGRAM`) is at `0x4020_0000` up to `0x8000_0000`, with `PROGRAM_LOW` below the sentry's block for a program linked low ([ADR x397](2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md)), and the pool of 2 MiB blocks is at IPA `0x8_0000_0000`. A program's memory is blocks of the pool, each an entry of a level 2 table.
- The sentry's code and statics share the first 1 MiB of its block, below the control block at `0x4010_0000`. Its stack is 64 KiB for the first thread.
- A world has 64 thread slots. A process holds at least one.
- The layer has no hard link: it creates, renames and removes files, and links a name only by symlink.
- A block of the pool that held code may still be in the instruction cache when it is used for other code.
- Linux's `execve` checks the file before it gives up the old program. Past that point a failure kills the process. It closes the descriptors marked close-on-exec and clears every register. A script's `#!` line is read from the first 256 bytes, and the new arguments are the interpreter, its one optional argument, the script's path, then the old arguments after the first. A chain stops after 4 rewrites (`ELOOP`).
- With `CLONE_VFORK` the parent is suspended until the child calls `execve` or ends. `wait4` reaps an ended child: a `pid` of -1 is any child, `WNOHANG` answers 0 when none has ended, and `ECHILD` means no child. A child that ended with `exit_group(n)` has the status `n << 8`. A process that ends is a zombie until its parent reaps it.

## Current State

### Loading a program

1. **One loader, shared by the host and the sentry** (`belljar-linux/src/elf.rs`, `no_std`, allocating nothing). It reads the ELF headers, places the program and its interpreter, and lays out the stack. The host uses it for the first program and the sentry for every `execve`; each copies the bytes into its own memory.
   - `ET_EXEC` is placed at its addresses. `ET_DYN` is placed at the start of program memory (`0x4020_0000`). A file has at most 16 loadable segments.
   - A `PT_INTERP` names a path read from the image, wherever its bytes lie in the program's file, as on Linux (a linker may append them after the segments), through its links (40 at most, as any path in the world resolves). The interpreter is placed at the next 2 MiB boundary after the program, and the world starts at its entry.
   - A program that names an interpreter the image does not hold, or a run with no image, is `Error::InterpreterNotFound { path }`, code `interpreter_not_found`, exit 2.
   - A file that is not an aarch64 program is `Error::NotAarch64Program`, code `not_aarch64_program`, before the image is mapped.
   - Program headers are checked at the boundary: every segment is inside program memory, and sizes and offsets are inside the file. Any damaged file is loaded or refused, and never panics.
2. **The stack carries the full auxiliary vector:** `AT_PHDR`, `AT_PHENT`, `AT_PHNUM`, `AT_PAGESZ` (4096), `AT_BASE` (the interpreter's base, 0 without one), `AT_FLAGS`, `AT_ENTRY` (the program's), `AT_UID`, `AT_EUID`, `AT_GID`, `AT_EGID` (0), `AT_PLATFORM` (`aarch64`), `AT_HWCAP` and `AT_HWCAP2` (below), `AT_CLKTCK` (100), `AT_SECURE` (0), `AT_RANDOM` (16 bytes from the host's `getrandom`) and `AT_EXECFN`. `AT_EXECFN` points at its own copy of the path above the environment, not at `argv[0]`.
3. **`AT_HWCAP` and `AT_HWCAP2` tell the vCPU's features that a program uses with no help from the kernel.** The host reads the vCPU's `ID_AA64PFR0_EL1`, `ID_AA64ISAR0_EL1` and `ID_AA64ISAR1_EL1` once, when it makes the platform, and works out Linux's bits from their fields by Linux's rules (`belljar_linux::caps`, a table of rows, tested on every system). Told: floating point and Advanced SIMD with half precision, the AES, PMULL, SHA-1, SHA-2, SHA-3, SHA-512, SM3 and SM4 instructions, CRC32, the LSE atomics, RDM, JSCVT, FCMA, LRCPC and its second level, DPB and its second level, dot product, FHM, FlagM and FlagM2, SB, FRINT, I8MM, BF16, DGH and RNDR. Never told, whatever the vCPU has, because each needs the kernel: the event stream, the CPUID emulation, SVE and SME ([ADR x397](2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md)), DIT and SSBS (bits of `PSTATE`), unaligned atomics, pointer authentication, BTI, MTE, ECV, AFP and MOPS. The host passes the two words in the control block, the program it starts gets them on its stack, the sentry's `execve` gives them to each program it starts, and `/proc/cpuinfo` names them. `HvfPlatform::caps` gives them to a caller.
4. **The image is executable at EL0,** read-only, so a loader can map a library's code from the image's file pages.
5. **Protections are accepted and not enforced.** `mmap` and `mprotect` accept every combination of `PROT_READ`, `PROT_WRITE` and `PROT_EXEC`, and a bit outside them is `EINVAL`. The arena stays readable, writable and executable, and the image read-only, whatever is asked. `mprotect` and `munmap` act on the loaded segments too, as a loader's RELRO and its unmapping of gaps need. The sandbox is the VM's boundary, not the protections inside it.
6. **`MAP_FIXED` and `MAP_FIXED_NOREPLACE` are answered.** An anonymous range is taken from the arena at the address asked, zeroed and given; `FIXED_NOREPLACE` over a range in use is `EEXIST`. A file mapping in the arena is a copy at the address asked. A fixed mapping of an image file is decided by [ADR tu5k](2026-12-10-174524-tu5k-image-file-mappings.md). Outside program memory the answer is `ENOMEM`.

### execve

6. **`execve` and `execveat` are answered in the sentry** (`belljar-linux/src/exec.rs`). `execveat` takes a folder descriptor and flags 0; `AT_EMPTY_PATH` and `AT_SYMLINK_NOFOLLOW` are `ENOSYS`, any other flag `EINVAL`. The path is resolved as `openat` resolves it: through the image in a sealed world and through the layer in a world with one, so a file the program wrote can be run. A relative name starts at the working folder.
7. **Everything is checked before the old program is given up, with Linux's answers and in Linux's order.**
   - First the file: a folder or a file with no execute bit is `EACCES`; a missing file, or an interpreter the world does not hold, is `ENOENT`.
   - Then the arguments are copied: one argument or variable over 128 KiB, all strings over 960 KiB, or a stack image over 1 MiB is `E2BIG`. A program that hits this, such as `rustc` calling a linker, retries with a response file.
   - Then the format: neither an aarch64 ELF nor a `#!` script is `ENOEXEC`, and so is a segment outside program memory. A chain of more than 4 scripts is `ELOOP`.
   - A bad pointer is `EFAULT`. A refusal leaves the old program as it was.
   - A process with more than one thread is `EAGAIN`.
8. **The arguments are staged in a pool block** while the old address space still holds them. The sentry backs the block, copies the strings, builds the new stack's image there, gives up the old program, copies the image to the top of the new stack, then gives the block back. The block is also where the ELF headers and a script's first line are read, so the sentry's stack takes no large buffer. The sentry reaches the block through the pool's mapping for EL1 (decision 24), whatever space runs.
9. **Giving up the old program** (`Heap::release_all`): every 2 MiB block that held the program's segments, break, mappings or stack goes back to the pool, with each range rounded out to whole blocks. The heap starts again with its break at the new program's loaded end rounded up to 2 MiB. Descriptors marked close-on-exec are closed; the mark is kept by `O_CLOEXEC`, `F_SETFD` and `F_DUPFD_CLOEXEC`, and read back by `F_GETFD`.
10. **The new program starts with Linux's registers.** The sentry answers with `Step::Exec` (the entry, the stack pointer, where `AT_RANDOM`'s bytes go) and asks the host for the random bytes with the forwarded `getrandom`. It sets `ELR_EL1`, `SP_EL0`, `TPIDR_EL0` to 0, `SPSR_EL1` as the host sets it at start, and `FPCR` and `FPSR` to 0. It zeroes all 31 general registers and the SIMD registers, and the vectors restore all 31 after an `execve`.
11. **A failure after the point of no return ends the world** as a guest fault, as Linux kills the process. Only the pool running out can cause one.
12. **Code the sentry writes is made visible to instruction fetch** (`Memory::sync_code`): after it copies a segment or a file mapping, it cleans the data cache to the point of unification (unless `CTR_EL0.IDC` says it need not) and invalidates the instruction cache (unless `CTR_EL0.DIC` says it need not).

### Calls of a C library and a shell

13. **The process is PID 1, user and group 0.** `getpid`, `getppid` (0 for PID 1), `gettid`, `getuid` and its kin, `getresuid` and `getresgid` answer for the calling process, and `getgroups` gives no supplementary group (0, or `EINVAL` for a negative size). `set_tid_address` and `set_robust_list` are accepted. `rseq` is `ENOSYS`, so glibc goes on without it. `pidfd_open` and `pidfd_send_signal` are `ENOSYS`, so Go waits with `wait4` and signals with `kill`. `prlimit64` gives the stack's limit (8 MiB) and the descriptors' limit, the rest unlimited, and a change is `EPERM`. `uname` gives `Linux`, `belljar`, `6.12.0-belljar`, `aarch64`. `prctl` accepts `PR_SET_NAME`, `PR_SET_DUMPABLE` and `PR_SET_VMA`, answers `PR_GET_NAME`, `PR_GET_DUMPABLE` and `PR_CAPBSET_READ`, and gives `EINVAL` for the rest. `ioctl` is `ENOTTY` for a terminal's requests: no descriptor is a terminal. The requests a pipe, a socket and a standard stream answer are in [ADR srkc](2026-12-10-224225-srkc-threads-locks-and-signals.md). Signal calls are decided in [ADR srkc](2026-12-10-224225-srkc-threads-locks-and-signals.md).
14. **Clocks** come from the guest's counter and the host's wall time at the world's start, written in the control block. `clock_gettime`, `clock_getres` and `gettimeofday` are answered in the guest with no exit; an unknown clock is `EINVAL`. The layer's times use the same clock.
15. **Devices and standard streams.** `/dev/null`, `/dev/zero`, `/dev/full`, `/dev/random` and `/dev/urandom` open in every world, whatever the image holds, and answer as Linux does. A read of a random device is forwarded to the host as `getrandom`. Descriptors 0, 1 and 2 name the standard streams ([ADR dpam](2026-12-11-000643-dpam-descriptors-pipes-and-events.md)): `fstat` describes them as pipes, and a read of 0 is the end of input. The host answers `getrandom`, `writev` to descriptors 1 and 2, and `exit` and `exit_group`.
16. **File-control calls.** `faccessat` and `faccessat2` answer by the entry's mode, as uid 0 would be answered, and refuse a write to a sealed world. `statx` gives what `newfstatat` gives. `statfs` and `fstatfs` answer a read-only file system, or a writable one with a layer. `fcntl` answers `F_GETFD`, `F_SETFD`, `F_GETFL`, `F_SETFL`, `F_DUPFD` and `F_DUPFD_CLOEXEC`; its lock commands and `flock` are decided in [ADR srkc](2026-12-10-224225-srkc-threads-locks-and-signals.md). `fadvise64` is 0 on a file and `ESPIPE` on a stream. The extended-attribute calls keep no attribute: `ENODATA` or an empty list, and a set is `EROFS` in a sealed world and `ENOTSUP` with a layer. `socket` is `EACCES`: a world has no network. `getsockname` and `getpeername` are `ENOTSOCK` on an open descriptor and `EBADF` on another.
17. **The calls a build makes.**
    - **`/proc/self/exe` is the path of the program the process runs.** `readlinkat` of exactly that path answers the absolute path of the file `execve` loaded (a script's is its interpreter, as on Linux), cut to the buffer's size with no end written. It is `EINVAL` for a size of 0 or less and `EFAULT` for a buffer that is not memory. The path is the real one: the layer's resolved path, or the image's path of the entry found. It is kept with the process (256 bytes in its record), set at the commit point of `execve`, copied by `fork` and `vfork`, and swapped in with the descriptors. The first program of a world has none, because the host loaded it from bytes: its `readlinkat` of the path is `ENOENT` until it calls `execve`. Any other path goes to the calls that were there.
    - **`getrusage`** with `RUSAGE_SELF`, `RUSAGE_CHILDREN` or `RUSAGE_THREAD` writes the 144 bytes of `struct rusage` as zeros, as `wait4` does. Another `who` is `EINVAL`, a bad buffer `EFAULT`. Nothing is measured.
    - **`linkat` makes the new name a copy,** as neither the layer nor the image holds a hard link: a file's bytes, a symlink's target (or, with `AT_SYMLINK_FOLLOW`, what it names), a FIFO or a socket node, with the old name's mode and time. A later change through one name is not seen through the other, and each counts one link. A folder is `EPERM`, a name taken `EEXIST`, a missing file `ENOENT`, a flag other than `AT_SYMLINK_FOLLOW` and `AT_EMPTY_PATH` `EINVAL`. A spill that cuts a file's copy short is kept, with the bytes copied, and the call asked again goes on from them. apk extracts a package's hard links with `linkat`, and a tree walked into an image holds each name as a file of its own, so a tree installed in a world has the digest it has on Linux. A sealed world refuses it with `EROFS`.
    - **`fchown` and `fchownat` accept the owner every file has:** user 0 and group 0, and -1 for "leave it". They change nothing and answer 0. Any other owner is `EPERM`. `EBADF` is a descriptor not open, `ENOENT` a path not there, and a sealed world refuses both with `EROFS`.
    - **Not carried:** a hard link, an owner other than 0, `/proc/self/exe` through a relative path or a link, and the rest of `/proc` that is not decided elsewhere.

### The table of processes

18. **A world has up to 64 processes** (`MAX_PROCS`), as many as thread slots. A const assertion keeps `MAX_PROCS` at most 64 and at most `MAX_THREADS`, because a process is a bit of a `u64` and a slot. Each process has its PID, its parent, its descriptor table and close-on-exec marks, its address space, its group and session, its working folder and umask, its `/proc/self/exe` path, and its state: running, or ended with a status. Each thread belongs to one process. The first process is PID 1; a new one takes the next thread ID as its PID. PIDs are never reused in a world. The next process when the table is full is `EAGAIN`, and reaping one frees its place.
19. **The table is a block of the sentry's area,** which only EL1 reaches (`PROCESSES_VA`). `sentry_start` backs it before it makes the sentry. A free process is all zeroes (tag 0, `Processes::NEW`), a pool block the world has not used is zeroes, and `Sentry::new` takes the table as an argument, marks every entry free and writes PID 1's alone. No static holds the table, so the sentry's code and statics keep more than 64 KiB of room below the control block, in a normal build and in a counts build; `sentry.ld` checks that they end below it. `sentry_start` checks its stack pointer: below the end of the tables it faults, so a sentry that grows over the tables stops every world at its start.
20. **The records of the address spaces are the memory's.** `Memory::space_records` gives at least `MAX_PROCS` of them, in a block of the sentry's area after the pipes' blocks (`RECORDS_VA`), backed at the first ask. The sentry asks when a process first needs a space of its own (a `fork`, or an `execve` in a space it shares) and whenever it moves between spaces. A world of one process backs nothing more.
21. **232 page tables** serve the address spaces, from after the wait words to the sentry's stack, with a bit each in `TABLES_FREE`. The host's `layout::is_space` accepts an ASID of 1 to 64. The wait words (one for each pipe, one for each process, the lock word and the poll word, [ADR dpam](2026-12-11-000643-dpam-descriptors-pipes-and-events.md)) end before the tables, which a const assertion checks in the sentry and in the host's layout.
22. **The clear after a world treats the sentry's own blocks by what they hold.** The sentry names the blocks it backs for its own memory (a thread's stack, the pipes, the records, inotify's area, the table) in a sparse set of one bit for each pool block (`SPARSE`, after the dirty set). The host zeroes the sentry's block and each sparse block only in the host pages that `mincore` says are in memory or paged out, then releases the range (`zero_held`). For up to eight dirty blocks, the host also uses this rule on program blocks (ADR bc8e). With larger sets it writes the other dirty blocks whole. Either way the block is left zero, so a bit left on a block the program later uses costs speed, not safety, and no world sees another's memory. The sparse set lies in the sentry's block, so each world starts with it empty. A failed `mincore` is the clear's failure, a `Host` error with the call `mincore`.

### An address space for each process

23. **A process that calls `execve` in a space it shares gets a space of its own:** a level 1 table and level 2 tables from the tables' range. The entries of the sentry's block, the image, the layer, the threads' stacks and the pipes are shared by every space. A process that already has its own space gives up its old program (decision 9).
    - Each space has an ASID, the process's slot plus one, in `TTBR0_EL1`. The program's entries are not global (`nG`), so the TLB keeps each process's apart, and a slot used again has its ASID's entries removed (`tlbi aside1is`).
    - The vCPU that runs the process switches its `TTBR0_EL1` to the new space at the point of no return, before the program is loaded. A thread a process starts runs its space: the host gives the new vCPU the `TTBR0_EL1` of the vCPU that asked.
    - The sentry finds an entry from the level 1 table of the space the calling vCPU runs, read once per call, and the shared entries from the first space's table, so a table made for the threads' stacks or the pipes is made for every space. The block it remembers as backed is the calling space's. These checks start once a second space exists, so a world of one process pays nothing for them.
    - The host reads a program's memory through the tables of the vCPU that asked, and accepts only a level 1 table in the tables' range.
    - Tables given back are taken before new ones, so spaces made and dropped in turn do not use the range up.
24. **The pool is mapped for EL1 in every space, at `0x78_0000_0000`,** with level 1 block entries, one for each GiB of the pool, so it costs no level 2 table. The sentry reaches any block of the pool through it, whatever space runs.
25. **The sentry answers a call in the calling process's space.** Only one space's record of the program's memory (its `Heap`) is loaded in the sentry; the others are in the records' block. A move to another space copies, and only what is in use: `Heap::copy_from` copies the record's bounds, its stack, its count and its first `count` spans. `enter_process` copies the loaded record into its place and copies the new space's record out. Every path of `Heap` reads `spans[..count]`, so what a record held past its count does no harm; the record left in place for the loaded space is not read while that space is loaded; a `fork` child's record is made with the same copy. A counts build counts the moves (`space_switches`, `space_switch_ticks`) and the lock takes that only ask whether a signal is due (`signal_checks`).
26. **The futex waits on the host are keyed by address space and address,** so two processes that wait on the same address in their own memory do not wake each other.
27. **The ring** ([ADR zyq4](2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md)) **carries the writes of the first space only:** its thread reads through the first space's tables, and a write from another space goes through `hvc #0`.

### vfork

28. **`clone` with `CLONE_VM | CLONE_VFORK` starts a process** that shares its parent's address space, on a new vCPU, with the parent's registers, the stack it was given and `x0` 0. Its descriptor table is a copy of its parent's: the descriptors name the same descriptions. The parent's thread waits on the host until the child calls `execve` or ends, then gets the child's PID. A child that ends before `execve` releases its parent and keeps the space. `CLONE_VFORK` without `CLONE_VM` is `ENOSYS`; an unaligned stack and an unknown option are `EINVAL`. A child that fails to start is undone.

### fork

29. **`clone` without `CLONE_VM` is a `fork`.** The flags it carries are the exit signal (`SIGCHLD` or none) and glibc's `CLONE_CHILD_SETTID`, `CLONE_CHILD_CLEARTID`, `CLONE_PARENT_SETTID` and `CLONE_SETTLS`; any other flag is `ENOSYS`. The child is a new process with one thread, the thread that forked, with its registers, `x0` 0, the parent's stack pointer when no stack is given, its own PID, a copy of the descriptors, and a copy of the parent's `Heap`. The parent is answered the child's PID and does not wait. A world with no records of spaces answers `ENOMEM`, one with no process left `EAGAIN`.
30. **A copy-on-write block is a block the entries of two spaces name, read-only,** in blocks of 2 MiB. `Memory::fork_space` makes a level 1 table, copies each of the calling space's level 2 tables, and marks every backed block of the program read-only in both copies (`AP[2]`) with a software bit (`COW`, bit 55). The pool counts the extra holders of each block (`Pool::share`, a byte for each block, cleared by `reset`); `Pool::free` is one holder's letting go, and a block is free when none is left. A world that never forks has no read-only block, and no write is checked.
31. **A write to a shared block gives the writer a block of its own.**
    - **From the program:** a permission fault on a write is handled by `sentry_abort`. If the other spaces have let go of the block (`Pool::is_shared` is false) the entry is made writable. Otherwise a block is taken, the 2 MiB copied through the pool's mapping, the copy cleaned for code, the entry made invalid, its TLB entries removed, and the new entry written (break before make). The old block loses a holder.
    - **From the sentry:** `bytes_mut`, a read into program memory and `zero` make the blocks writable first. A shared block zeroed whole is let go of and not copied. A forwarded `getrandom`, which the host answers by writing, has its buffer made writable at the sentry's check.
    - **From the host:** `layout::translate` reads a block with `COW` set and refuses to write one, so no host write reaches a shared block.
32. **A fault's copy is made after the sentry's lock,** when the vCPU holds the lock (more than one thread is alive). Under the lock the sentry takes the copy's block and pins the source (the pins of the zeroing after the lock, [ADR 2qux](2026-12-10-105108-2qux-guest-memory.md)). It reads the entry, when the source last became free (`Pool::freed_at`), and the world's count of `fork`s. Then it lets the lock go and copies. A child-only ID write can also copy outside the lock before launch (ADR q5ty). Other sentry writes and single-threaded faults copy synchronously.
    - The source cannot change while it is copied: freeing a block, letting go of a share and sharing it for a `fork` all wait for its pins. The pin is dropped before the lock is taken again, because a vCPU that frees the source waits for the pin while it holds the lock.
    - With the lock taken again, the copy is named and the source let go only if the entry still reads as it did, `freed_at` of the source is unchanged, and no `fork` was made. Otherwise the copy goes back to the pool and the write runs again. A thread whose process ended meanwhile gives the copy back and ends.
    - A counts build counts every copy (`block_copies`, `block_copy_ticks`), those made after the lock (`block_copies_outside`) and those that went back (`block_copies_dropped`).
    - The zeroings a vCPU keeps for after the lock take one word each (block, offset and length in 14, 21 and 22 bits), to leave room in the sentry's block.
33. **The parent's stale translations are removed:** the parent's ASID is invalidated on every vCPU (`tlbi aside1is`) after its entries are made read-only, and the child's before it runs. A write by another thread of the parent that lands between the marking and the invalidation is before the fork, as on Linux.
34. **The child starts in its own space.** `hvc #5` takes the child's `TTBR0_EL1` in `x4`; `layout::is_space` accepts only a table of the tables' range. The child's ID word (`CLONE_CHILD_SETTID`) is written with the processor in the child's space, and the parent's (`CLONE_PARENT_SETTID`) in the parent's after the copy, so each sees its own.
35. **A fork that cannot be made leaves nothing.** When a table runs out, the copies made so far are given back, the parent is untouched, and the answer is `ENOMEM`. A child the host could not start is undone with its space. `free_space` takes the first space no process runs and no unreaped child holds, so a parent with one unreaped child can start another.

### Ending a process and waiting

36. **`exit_group` of a process other than PID 1 ends that process alone,** and so does the `exit` of its last thread. Its descriptors are closed, its blocks go back to the pool, and it is a zombie with its status until reaped; its tables go when it is reaped. Its children become PID 1's. A parent waiting for a `vfork` resumes. `exit_group` of PID 1 ends the world, as the end of a container's first process ends every other.
    - Its other threads are stopped by the host (`hvc #6`, kind 4) before the caller ends. A thread may be inside the sentry holding its lock, so a stopped vCPU leaves only where that is safe: while it runs the program, or waits or sleeps on the host. One stopped in the sentry is stopped again until it is out, and a thread that enters the sentry after its process ended ends there. Their slots stay taken until all have left, and a new thread takes a slot only once the vCPU that ran it before has left. How a process stays ending until its threads have stopped is in [ADR srkc](2026-12-10-224225-srkc-threads-locks-and-signals.md).
37. **`wait4` reaps a child** with Linux's answers: the status `n << 8` at `status` if given, the `rusage` zeroed if given, `WNOHANG`, `ECHILD`. An unknown option is `EINVAL`. A `wait4` that must wait does so on the host, on the waiting process's counter of ended children (a word in the sentry's block), as a pipe's wait does. `waitid` is not answered: it ends the run as an unknown call ([ADR x397](2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md)).

### Groups and sessions

38. **Each process has a group and a session.** PID 1 leads both at the start. A child of `vfork` or `fork` starts in its parent's, and `execve` keeps them. No process has a controlling terminal.
39. **`setsid()`:** the caller leads a new session and a new group named by its PID, and gets that PID. A caller whose PID already names a group is `EPERM`, and so is a session leader.
40. **`setpgid(pid, pgid)`** with Linux's rules and errnos. 0 names the caller, and a `pgid` of 0 is the target's own PID. A negative group is `EINVAL`. The target must be the caller or a child of the caller, else `ESRCH`; a thread ID that names no process is `EINVAL`. A child in another session is `EPERM`, and a child that has called `execve` is `EACCES`. A session leader stays where it is (`EPERM`), PID 1 included. A group other than the target's own PID must exist in the caller's session, or the call is `EPERM`.
41. **`getpgid(pid)` and `getsid(pid)`** answer for any process still in the table, an ended one not yet reaped included. 0 names the caller; any other number is `ESRCH`. The PID arguments of the four calls are C `int`s, sign-extended from their low 32 bits.
42. **A signal or a wait can name a group.** `kill(0, sig)` signals the caller's group and `kill(-n, sig)` group `n`; `wait4(0, …)` waits for a child in the caller's group and `wait4(-n, …)` for a child in group `n`. A group with no process is `ESRCH` for `kill`, and with no child `ECHILD` for `wait4`. `kill(-1, …)` is decided in [ADR srkc](2026-12-10-224225-srkc-threads-locks-and-signals.md).
43. **A background process ends with its world.** A world ends when PID 1 ends, so a daemon a program leaves behind stops then, and what it wrote up to then is in the layer.

### A working folder and a umask for each process

44. **The working folder is an open description of a folder that no descriptor names.** A process starts with none, which is the root. `chdir(path)` opens the folder as `openat` with `O_DIRECTORY` does, takes the description from the descriptor it was given, and makes it the working folder, as `fchdir(fd)` does with the description its descriptor names. The one before loses its name. `chdir` gives `ENOENT`, `ENOTDIR`, `ELOOP` and `EFAULT` as an open of that path would; `fchdir` gives `EBADF` for a descriptor not open and `ENOTDIR` for one that is not a folder.
45. **Relative paths start there.** `AT_FDCWD`, in every call that takes a `dirfd` and in `execve` and `statfs`, names the working folder: its number for a path resolved in the image, its path for one resolved in the layer. `..` goes up as from any folder.
46. **`getcwd`** writes `/`, the folder's real path from the root (symlinks resolved) and the end, and answers the bytes written, the end included. `ERANGE` is a buffer too small, `EFAULT` one that is not memory.
47. **`umask(mask)`** sets the process's mask to the nine permission bits of `mask` and answers the old one. A process starts with `022`. A new file or folder of the layer is made with `mode & ~mask`.
48. **Each process has its own, and a child starts with its parent's.** The folder and the mask are kept with the descriptors and swapped in with them. `fork` and `vfork` copy both, the child naming the parent's description; `execve` keeps both; a process that ends gives its name of the folder back, so a description lives until the last process that names it ends.
49. **A working folder takes one of the world's open-file descriptions while it is not the root;** a world holds one description fewer for each distinct folder its processes have as working folders. `chdir` is `EMFILE` when none is free, and needs one free descriptor for the moment it takes to open the folder. A process that never calls `chdir` takes none.
50. **Not carried:** `chroot`, `chdir` to a folder whose path is longer than the layer's path limit, `/proc/self/cwd`, and a working folder that is removed or renamed while it is one (its path stays as it was).

## Consequences

- A dynamically linked program of a real distribution runs in a world unchanged, through its own loader, with its libraries mapped from the image's pages. Every call a C library makes at start is answered by Linux's rules or refused with Linux's errno, never by a guess.
- `posix_spawn`, `std::process::Command`, `make`, a shell's `exec`, a shell's pipeline and `cargo` starting `rustc` all start other programs from the image or the layer. `cargo` and `rustc` find their own paths and run in a package's folder.
- The host and the sentry load programs with one parser and one stack layout, so a fix to either reaches both.
- A harness can start a command in its own group and end the command and its children with one signal.
- Page protections are not enforced inside a world. A program can write its own code or its RELRO. The VM's boundary still holds.
- A C library and a compiler's outline atomics pick the vCPU's fast instructions, such as the LSE atomics in place of exclusive loops. A cold build of carboy is not measurably faster for it (ledgerbook measurement `belljar-step-6y-hwcap`: the spreads overlap); the gain is for programs that hash or contend.
- A world tells its programs the features of the Mac it runs on, so two Macs can differ in what a program picks. A deterministic mode presents a fixed set (the product's plan).
- Arguments are limited to about half of Linux's total. A process with threads cannot `execve`.
- Every call looks at its thread's process to find its descriptors and space; a world of one process pays no more than that.
- A fork costs the copies of the level 2 tables and no block. The first write after it costs a block of 2 MiB for the writer, so a process that forks often and keeps writing pays the copy of every block it writes while a child lives. A fork needs as many level 2 tables again as its parent holds, so a process that spreads over many GiB of its window can run out of tables (`ENOMEM`).
- Two spaces that write one shared block at once both copy it: more copies and memory traffic than if one took it over. The fault path has one more rule of order: a pin is dropped before the lock is taken again, and the copy is checked before it is named.
- A world that forks counts each shared block once in `sysinfo`'s free memory.
- A world that makes a space of its own holds one more 2 MiB block for the records until it ends. Every world backs one more pool block for the table of processes, of which it touches about 390 KB, so a small world starts a little slower than it would with the table in `.bss`.
- For sparse blocks and small dirty sets the clear depends on `mincore` reporting all resident and paged-out pages. A missed page would leave bytes for the next world.
- A record in the records' block may hold stale spans past its count. That is safe only while every path reads `spans[..count]`.
- A world cannot make a hard link. A program that needs one and does not fall back to a copy fails with `EPERM`. `cargo` copies each artifact it would have linked, a second file in the layer for each, counted against the layer's budget.
- A background process cannot outlive PID 1: a world is one run.
- A working folder takes one description of the world's table for each distinct folder, and a path from `getcwd` of a folder renamed afterwards is stale.
- `Sentry::new` takes a `&mut Processes`, and a memory gives the records through `Memory::space_records`.

## Alternatives considered

- **`AT_HWCAP` and `AT_HWCAP2` 0.** Safe on every vCPU, but a C library and every outline atomic then take their plain paths, slower than the vCPU allows. Replaced by the features the vCPU reports.
- **Every feature the vCPU reports.** A program would use pointer authentication, BTI, MTE or MOPS, which need the kernel's keys, page bits, tags or fix-ups that the sentry does not give. Rejected for the features a program uses alone.
- **The sentry reads the ID registers itself, with `mrs`.** It sees the same values, but the host then could not give the words to a caller or fix them for a deterministic mode. Rejected.
- **Load the libraries in the host and give the program a prepared image of memory.** Rejected: a second dynamic loader to keep, which diverges from the program's own.
- **Read the interpreter from the host's file system.** Rejected: nothing outside the image is reachable.
- **Enforce protections, with a page table for each mapping.** Rejected: a TLB flush on every change, glibc changes protections dozens of times at start, and the boundary is the VM.
- **Give `rseq` a registration.** Rejected: glibc goes on without it on `ENOSYS`.
- **The host loads on `execve`, as it loads the first program.** Rejected: the host would have to read the layer, and each `execve` would cost a host crossing with the whole file.
- **The sentry loads the first program too, from a file the host stages.** Rejected: the staging costs a copy the host's own load does not.
- **A buffer for the arguments in the sentry's block.** Rejected: too small for Linux's 2 MiB, and the pool block costs nothing until an `execve` uses it.
- **`AT_RANDOM` from a generator seeded once.** Rejected: hand-written cryptography, which the dependency rules leave to a library.
- **One VM for each process.** Rejected: one VM for each host process, and a channel between processes for every pipe and wait.
- **One address space for every process, each program at its own addresses.** Rejected: static programs have fixed addresses, processes would see each other's memory, and the break and the window would be split.
- **Stop a process's other threads wherever they are.** Rejected: a thread stopped inside the sentry may hold its lock, and every other thread would wait for ever.
- **Free a stopped thread's slot at once.** Rejected: a new thread could take it while the old vCPU still runs on its sentry stack.
- **A copy of the parent's memory on `vfork`.** Rejected: `vfork` promises the child the parent's memory.
- **Copy every block at a `fork`.** Rejected: it costs the whole of a process's memory, and `cargo` forks with a large heap and execs at once.
- **4 KiB pages (level 3 tables) for copy-on-write.** Not chosen: every backed block would need a table, the pool and the give-back are in blocks, and the copy matters only for a child's first writes before its `execve`.
- **Copy-on-write in the VM's stage 2.** Rejected: one stage 2 for the whole VM, so two processes could not have different blocks at one guest address.
- **A reference count in the table entry.** Rejected: the entries are the hardware walker's; the count is the pool's.
- **Share level 2 tables until a write.** Rejected: a table read-only for one space and writable for another must be split at the first write, with the same copy and more state.
- **`vfork` semantics for every `fork`.** Rejected: a child that writes before its `execve` would change its parent's memory.
- **Keep the pin until the lock is taken again.** Rejected: the copier and a vCPU that frees the source would deadlock.
- **A count of lets-go for each block, in place of `freed_at` and the fork count.** Rejected: 16,384 blocks need 32 KiB of statics, more than the sentry's block has left.
- **Copy after the lock for the sentry's own writes too.** Rejected: letting the lock go in the middle of a call is what the zeroing after the lock rejected.
- **Keep the table of processes in the sentry, or in `.bss`.** Rejected: it grew the value `sentry_start` builds and moved (slower start for every world), or used up the room of the sentry's block. The table is a block of the sentry's area.
- **Build the sentry in place in its static.** Rejected: the compiler builds a temporary whatever the expression.
- **Page tables from the pool.** Rejected: the host would have to trust tables outside the sentry's block when it reads a program's memory. 232 tables hold 64 processes of a dynamic program.
- **32 processes.** Rejected: fewer than thread slots, and Node's 20 commands already take 21.
- **Check residency for every dirty block at every size.** A build writes most blocks whole, so asking first costs more. ADR bc8e limits the extra checks to small sets.
- **Skip the clear of the table's block,** or release dirty blocks with no zeroing. Rejected: the block would carry the last world's records, and `MADV_FREE_REUSABLE` lets the kernel keep a page's bytes.
- **Keep each space's record in place and name the loaded one by index; a dirty flag so an unchanged record is not copied back.** Rejected: the memory trait's records would have to move out of `Memory`, and what remains is about 1% of the held time.
- **Answer `setsid` with the caller's PID and keep one group, or refuse it with `EPERM`.** Rejected: `kill(-pid)` would reach every process, a detached child would stay in its parent's group, and a wrong answer is worse than a working call.
- **Keep a world running until its last process ends.** Rejected: a run would last as long as a program's daemon, and a harness waits for its command.
- **A path kept in the process and resolved at each relative call.** Rejected: a string copy and a lookup on every relative call; a description keeps the number and path already resolved.
- **A working folder that is a descriptor beyond the table.** Rejected: it changes every table for the one place it is used.
- **Leave `chdir` at `ENOSYS`.** Rejected: `cargo` does not start `rustc` without it.
- **`linkat` refused with `EPERM`,** as Linux answers on a file system with no hard links, for the caller to copy. It was the decision while the programs that link copied on the refusal. apk does not: it fails each package whose files are hard links, such as ncurses' terminfo, so the userland does not install in a world. Rejected.
- **Hard links in the layer,** a row that shares another's extents. A change to another product, and a tree walked into an image would still not keep them. Not taken while a copy gives the same tree.
- **`EXDEV` for `linkat`.** Rejected: it names a cause that is not true, as both names are in one file system.
- **`ENOSYS` for `fchown` and `getrusage`.** Rejected: `cargo` does not start without them.
- **Keep `/proc/self/exe`'s path in the layer's pool.** Rejected: the pool belongs to descriptions, and 256 bytes in the process's record go with `fork`.
