+++
id = "chrysopoet/belljar/srkc"
area = "design"
needs = ["chrysopoet/belljar/4bc4", "chrysopoet/belljar/x397", "chrysopoet/belljar/zyq4", "chrysopoet/belljar/as6z", "chrysopoet/belljar/2qux", "chrysopoet/belljar/jup3"]

[[claim]]
id = "c1"
text = "A clone that shares memory starts a thread on a new vCPU and writes its ID to the parent's word"
check = "test crates/belljar-linux/tests/threads.rs::a_thread_clone_asks_the_host_to_start_it_and_writes_its_id"

[[claim]]
id = "c2"
text = "The first thread is never freed; up to the thread limit a new thread starts, the next is EAGAIN, and a failed start frees its slot"
check = "test crates/belljar-linux/tests/threads.rs::the_slots_run_out_and_a_failed_start_frees_its_slot"

[[claim]]
id = "c3"
text = "A world runs up to 64 threads and refuses the next"
check = "test crates/belljar-hvf/tests/threads.rs::a_world_runs_up_to_64_threads_and_refuses_the_next"

[[claim]]
id = "c4"
text = "Threads share memory, have their own IDs and are joined"
check = "test crates/belljar-hvf/tests/threads.rs::threads_share_memory_have_their_own_ids_and_are_joined"

[[claim]]
id = "c5"
text = "A thread's exit clears its ID word, and the last thread's exit ends the world"
check = "test crates/belljar-linux/tests/threads.rs::a_thread_end_clears_its_id_word_and_the_last_end_ends_the_world"

[[claim]]
id = "c6"
text = "A futex wait goes to the host only while the word has its value; a changed word is EAGAIN, a misaligned address EINVAL, an unmapped one EFAULT"
check = "test crates/belljar-linux/tests/threads.rs::a_futex_wait_goes_to_the_host_only_while_the_word_holds_its_value"

[[claim]]
id = "c7"
text = "A futex timeout is relative for WAIT and absolute for WAIT_BITSET"
check = "test crates/belljar-linux/tests/threads.rs::a_futex_timeout_is_relative_for_wait_and_absolute_for_wait_bitset"

[[claim]]
id = "c8"
text = "A futex hands a word between two threads, and a freed slot starts a thread again"
check = "test crates/belljar-hvf/tests/threads.rs::a_futex_hands_a_word_between_two_threads_and_a_thread_starts_again_in_a_freed_slot"

[[claim]]
id = "c9"
text = "A wait sleeps until a wake on its word"
check = "test crates/belljar-hvf/src/crew.rs::a_wait_sleeps_until_a_wake_on_its_word"

[[claim]]
id = "c10"
text = "A wake reaches only the waits of its bitset and count"
check = "test crates/belljar-hvf/src/crew.rs::a_wake_reaches_only_the_waits_of_its_bitset_and_count"

[[claim]]
id = "c11"
text = "A wait on a changed or unmapped word, or with a timeout, does not sleep forever"
check = "test crates/belljar-hvf/src/crew.rs::a_changed_word_an_unmapped_word_and_a_timeout_do_not_sleep_forever"

[[claim]]
id = "c12"
text = "The end of the world stops every wait, sleep and start"
check = "test crates/belljar-hvf/src/crew.rs::the_end_stops_every_wait_and_sleep_and_every_start"

[[claim]]
id = "c13"
text = "Any thread's exit ends the world, whatever the others do"
check = "test crates/belljar-hvf/tests/threads.rs::any_thread_ends_the_world_whatever_the_others_do"

[[claim]]
id = "c14"
text = "A sleep goes to the host for the time left, and is absolute for an absolute clock"
check = "test crates/belljar-linux/tests/threads.rs::a_sleep_goes_to_the_host_for_the_time_left"

[[claim]]
id = "c15"
text = "A sleep lasts its time"
check = "test crates/belljar-hvf/tests/threads.rs::a_sleep_lasts_its_time"

[[claim]]
id = "c16"
text = "ppoll answers at once for descriptors that are ready"
check = "test crates/belljar-linux/tests/threads.rs::ppoll_finds_every_descriptor_ready_and_waits_only_when_asked_for_nothing"

[[claim]]
id = "c17"
text = "The program is told the host's CPUs, at most 64, as the sentry takes them from the host"
check = "test crates/belljar-linux/tests/threads.rs::the_program_is_told_the_hosts_cpus"

[[claim]]
id = "c18"
text = "A thread's fault ends the world and reports the program's own syndrome"
check = "test crates/belljar-hvf/tests/threads.rs::a_thread_that_faults_ends_the_world_with_the_fault"

[[claim]]
id = "c19"
text = "A flock held through one open description keeps another description of the same file apart, and a waiter takes the lock once it is let go"
check = "test crates/belljar-linux/tests/locks.rs::flock_keeps_two_processes_apart_and_a_waiter_takes_the_lock_once_it_is_let_go"

[[claim]]
id = "c20"
text = "Record locks cover byte ranges, a forked child is another owner of them, and F_GETLK reports the holder's PID and range"
check = "test crates/belljar-linux/tests/locks.rs::record_locks_cover_byte_ranges_and_f_getlk_names_the_holder"

[[claim]]
id = "c21"
text = "Adjacent locks of one owner join, and a downgrade to a read lock lets a reader in"
check = "test crates/belljar-linux/tests/locks.rs::locks_of_one_owner_join_and_a_downgrade_lets_readers_in"

[[claim]]
id = "c22"
text = "A flock lock belongs to its open description, so a forked child shares it until the last descriptor of that description closes"
check = "test crates/belljar-linux/tests/locks.rs::a_flock_lock_is_the_descriptions_so_a_forked_child_shares_it_until_the_last_close"

[[claim]]
id = "c23"
text = "A refused flock conversion leaves the file unlocked by the converting description"
check = "test crates/belljar-linux/tests/locks.rs::a_flock_conversion_lets_go_first_so_a_refused_one_leaves_the_file_unlocked"

[[claim]]
id = "c24"
text = "flock refuses the operations, flags and descriptors that Linux refuses"
check = "test crates/belljar-linux/tests/locks.rs::flock_refuses_what_linux_refuses"

[[claim]]
id = "c25"
text = "Record lock commands refuse a write lock on a read-only descriptor and an unknown lock type as Linux does"
check = "test crates/belljar-linux/tests/locks.rs::record_lock_commands_refuse_what_linux_refuses"

[[claim]]
id = "c26"
text = "A lock range may count from the current offset or from the end of the file"
check = "test crates/belljar-linux/tests/locks.rs::a_range_counts_from_the_offset_or_the_end_of_the_file"

[[claim]]
id = "c27"
text = "A record lock goes when its process closes any descriptor of the file, and when the process ends, which wakes its waiter"
check = "test crates/belljar-linux/tests/locks.rs::a_record_lock_goes_when_its_process_closes_any_descriptor_of_the_file_or_ends"

[[claim]]
id = "c28"
text = "A dup2 over a descriptor of the file releases the record lock that descriptor's process held"
check = "test crates/belljar-linux/tests/locks.rs::a_dup2_over_a_descriptor_of_the_file_lets_the_record_lock_go"

[[claim]]
id = "c29"
text = "A record lock wait that would close a cycle of waiting processes is refused with EDEADLK"
check = "test crates/belljar-linux/tests/locks.rs::a_record_lock_that_would_close_a_cycle_is_edeadlk"

[[claim]]
id = "c30"
text = "A thread that waits on something other than a lock is taken to wait for no lock"
check = "test crates/belljar-linux/tests/locks.rs::a_thread_that_waits_for_something_else_waits_for_no_lock"

[[claim]]
id = "c31"
text = "Open-file-description locks belong to their description and conflict with record locks held by another description"
check = "test crates/belljar-linux/tests/locks.rs::open_file_description_locks_belong_to_the_description_and_meet_record_locks"

[[claim]]
id = "c32"
text = "A lock beyond the table's capacity is refused with ENOLCK, while a lock that joins two neighbours still succeeds"
check = "test crates/belljar-linux/tests/locks.rs::a_full_table_is_enolck_and_a_lock_that_needs_no_new_entry_still_works"

[[claim]]
id = "c33"
text = "A signal cuts a lock wait short with EINTR, and flock restarts after a handler with SA_RESTART"
check = "test crates/belljar-linux/tests/locks.rs::a_lock_wait_is_cut_short_by_a_signal_and_flock_and_fcntl_restart_with_sa_restart"

[[claim]]
id = "c34"
text = "A lock's byte range is worked out as Linux does, refusing a negative start and a range that overflows the largest offset"
check = "test crates/belljar-linux/src/lock.rs::a_range_is_worked_out_as_linux_does"

[[claim]]
id = "c35"
text = "A child waits for its parent's flock and takes it once it is let go"
check = "test crates/belljar-hvf/tests/locks.rs::a_child_waits_for_its_parents_flock_and_takes_it_once_let_go"

[[claim]]
id = "c36"
text = "A child waits for its parent's record lock, and F_GETLK names the parent"
check = "test crates/belljar-hvf/tests/locks.rs::a_child_waits_for_its_parents_record_lock_and_f_getlk_names_the_parent"

[[claim]]
id = "c37"
text = "A cycle of record locks between two processes is refused with EDEADLK in a world"
check = "test crates/belljar-hvf/tests/locks.rs::a_cycle_of_record_locks_is_edeadlk"

[[claim]]
id = "c38"
text = "A record lock goes when the process holding it exits"
check = "test crates/belljar-hvf/tests/locks.rs::a_record_lock_goes_with_the_process_that_held_it"

[[claim]]
id = "c39"
text = "A process whose thread is still running is not reaped, and its parent's wait is answered only after the thread has stopped"
check = "test crates/belljar-linux/tests/processes.rs::a_process_with_threads_running_is_not_reaped_until_they_have_stopped"

[[claim]]
id = "c40"
text = "Children that end with a thread still running leave the memory of other processes as it was"
check = "test crates/belljar-hvf/tests/fork.rs::a_process_that_ends_with_a_thread_running_leaves_no_trace_in_the_memory_others_get"

[[claim]]
id = "c41"
text = "A thread of a process that a signal ended is given no signal"
check = "test crates/belljar-linux/tests/processes.rs::a_thread_of_a_process_a_signal_ended_has_no_signal_due"

[[claim]]
id = "c42"
text = "A process ended while one of its threads is being started is not reaped until that thread has been started and stopped"
check = "test crates/belljar-linux/tests/processes.rs::a_process_ended_while_its_thread_is_being_started_ends_when_that_thread_has_stopped"

[[claim]]
id = "c43"
text = "A thread the host cannot start in an ended process does not keep the process from ending"
check = "test crates/belljar-linux/tests/processes.rs::a_thread_the_host_cannot_start_in_an_ended_process_lets_the_process_end"

[[claim]]
id = "c44"
text = "A child with a running thread that ends by exit_group or by a kill from its parent leaves another process's memory as it was, while that process checks it"
check = "test crates/belljar-hvf/tests/fork.rs::a_process_that_ends_with_a_thread_running_ends_in_its_own_space_while_others_make_calls"

[[claim]]
id = "c45"
text = "The signal word is set while a signal is due to a thread and cleared once nothing is due"
check = "test crates/belljar-linux/tests/signals.rs::the_signal_word_follows_the_slots_that_may_have_a_signal_due"

[[claim]]
id = "c46"
text = "An action is kept and read back, and SIGKILL and SIGSTOP cannot be caught"
check = "test crates/belljar-linux/tests/signals.rs::an_action_is_kept_and_read_back_and_two_signals_cannot_be_caught"

[[claim]]
id = "c47"
text = "A mask changes by how and never holds SIGKILL or SIGSTOP"
check = "test crates/belljar-linux/tests/signals.rs::a_mask_is_changed_by_how_and_never_holds_kill_or_stop"

[[claim]]
id = "c48"
text = "An alternate stack is kept and must be big enough"
check = "test crates/belljar-linux/tests/signals.rs::an_alternate_stack_is_kept_and_must_be_big_enough"

[[claim]]
id = "c49"
text = "A handler runs on a frame in Linux's layout, and rt_sigreturn restores the registers and the mask"
check = "test crates/belljar-linux/tests/signals.rs::a_signal_to_oneself_runs_its_handler_on_a_frame_and_sigreturn_undoes_it"

[[claim]]
id = "c50"
text = "A handler runs on a frame and rt_sigreturn restores every register"
check = "test crates/belljar-hvf/tests/signals.rs::a_handler_runs_on_a_frame_and_rt_sigreturn_restores_every_register"

[[claim]]
id = "c51"
text = "SA_NODEFER keeps the signal out of the mask and SA_RESETHAND resets the action"
check = "test crates/belljar-linux/tests/signals.rs::a_frame_sets_no_mask_for_nodefer_and_resets_the_action_for_resethand"

[[claim]]
id = "c52"
text = "A handler with SA_ONSTACK runs on the alternate stack"
check = "test crates/belljar-linux/tests/signals.rs::a_handler_runs_on_the_alternate_stack_when_it_asks"

[[claim]]
id = "c53"
text = "A call cut short by a signal is restarted only with SA_RESTART, and only for read"
check = "test crates/belljar-linux/tests/signals.rs::a_call_cut_short_restarts_only_with_sa_restart_and_only_for_calls_that_restart"

[[claim]]
id = "c54"
text = "A read cut short by a signal starts again with SA_RESTART"
check = "test crates/belljar-hvf/tests/signals.rs::a_read_cut_short_starts_again_with_sa_restart"

[[claim]]
id = "c55"
text = "A thread blocked in read is cut short by tgkill"
check = "test crates/belljar-hvf/tests/signals.rs::a_thread_blocked_in_read_is_cut_short_by_tgkill_as_cargos_jobserver_needs"

[[claim]]
id = "c56"
text = "An ignored signal is discarded, and a blocked one stays pending until it is unblocked"
check = "test crates/belljar-linux/tests/signals.rs::an_ignored_signal_is_discarded_and_a_blocked_one_waits_until_it_is_not"

[[claim]]
id = "c57"
text = "A signal whose default ends the world exits with 128 plus its number"
check = "test crates/belljar-linux/tests/signals.rs::a_signal_whose_default_ends_the_world_gives_128_plus_its_number"

[[claim]]
id = "c58"
text = "A signal ends another process at once, and its parent reads the signal from wait4"
check = "test crates/belljar-linux/tests/signals.rs::a_signal_ends_another_process_at_once_and_its_parent_reads_the_signal_from_wait4"

[[claim]]
id = "c59"
text = "A process that kills itself ends with the signal"
check = "test crates/belljar-linux/tests/signals.rs::a_process_that_kills_itself_ends_with_the_signal"

[[claim]]
id = "c60"
text = "kill ends a process that never calls the sentry"
check = "test crates/belljar-hvf/tests/signals.rs::kill_ends_a_process_that_never_calls_the_sentry_and_a_signal_to_oneself_ends_a_child"

[[claim]]
id = "c61"
text = "A child's end signals its parent only when the parent has a handler"
check = "test crates/belljar-linux/tests/signals.rs::a_child_that_ends_signals_its_parent_only_when_it_has_a_handler"

[[claim]]
id = "c62"
text = "A write with no reader raises SIGPIPE, and EPIPE follows unless SIGPIPE is ignored"
check = "test crates/belljar-linux/tests/signals.rs::a_write_to_a_pipe_with_no_reader_is_epipe_after_a_sigpipe_that_may_be_ignored"

[[claim]]
id = "c63"
text = "A wait is cut short by a signal, and a call that would wait finds a due signal first"
check = "test crates/belljar-linux/tests/signals.rs::a_wait_is_cut_short_by_a_signal_and_a_call_that_would_wait_finds_it_first"

[[claim]]
id = "c64"
text = "A poll cut short by a signal is EINTR and forgets its time"
check = "test crates/belljar-linux/tests/signals.rs::a_poll_cut_short_by_a_signal_is_eintr_and_forgets_its_time"

[[claim]]
id = "c65"
text = "execve makes caught signals default again and keeps the ignored ones"
check = "test crates/belljar-linux/tests/signals.rs::execve_makes_caught_signals_default_again_and_keeps_ignored_ones"

[[claim]]
id = "c66"
text = "rt_sigreturn refuses a stack that is not a frame"
check = "test crates/belljar-linux/tests/signals.rs::rt_sigreturn_refuses_a_stack_that_is_not_a_frame"

[[claim]]
id = "c67"
text = "An interrupt ends one wait or sleep of its thread, once"
check = "test crates/belljar-hvf/src/crew.rs::an_interrupt_ends_the_wait_or_sleep_of_its_thread_once"

[[claim]]
id = "c68"
text = "A suspend keeps the wait's mask, so a signal that mask blocks does not end it, and a signal it lets through ends it with EINTR"
check = "test crates/belljar-linux/tests/signals.rs::sigsuspend_waits_with_its_mask_until_a_signal_and_the_handlers_return_gives_the_old_mask_back"

[[claim]]
id = "c69"
text = "The handler of a signal that ends a suspend runs with the wait's mask and its own signal, and the thread's own mask comes back when the handler returns"
check = "test crates/belljar-linux/tests/signals.rs::sigsuspend_waits_with_its_mask_until_a_signal_and_the_handlers_return_gives_the_old_mask_back"

[[claim]]
id = "c70"
text = "A signal already pending that the wait's mask lets through ends a suspend at once with EINTR"
check = "test crates/belljar-linux/tests/signals.rs::sigsuspend_with_a_signal_its_mask_lets_through_ends_at_once"

[[claim]]
id = "c71"
text = "A wait mask of the wrong size is refused with EINVAL and an unreadable one with EFAULT, and a poll with a mask that returns with nothing due leaves the thread's own mask back"
check = "test crates/belljar-linux/tests/signals.rs::a_wait_mask_is_checked_and_given_back_when_the_call_returns_with_no_signal"

[[claim]]
id = "c72"
text = "A program's suspend with a mask is ended by a thread's signal and by a child's end, and it prints the output the program expects"
check = "test crates/belljar-hvf/tests/signals.rs::sigsuspend_waits_with_its_mask_until_a_signal_or_a_childs_end_as_a_shells_wait_does"

[[claim]]
id = "c73"
text = "A handler set with no restorer returns through the code the sentry writes in the frame"
check = "test crates/belljar-linux/tests/signals.rs::a_handler_set_with_no_restorer_still_returns_through_the_frames_code"

[[claim]]
id = "c74"
text = "A device on descriptor 0 does not take the calls whose first argument is an address, such as mmap and brk"
check = "test crates/belljar-linux/tests/devices.rs::a_device_on_descriptor_0_does_not_take_the_calls_that_start_with_an_address"

[[claim]]
id = "c75"
text = "A descriptor argument is an int, so AT_FDCWD with zero upper bits is still the working folder"
check = "test crates/belljar-linux/tests/devices.rs::a_descriptor_is_an_int_so_at_fdcwd_with_zero_upper_bits_is_still_the_working_folder"

[[claim]]
id = "c76"
text = "copy_file_range, sendfile and splice are ENOSYS, so a copy falls back to read and write"
check = "test crates/belljar-linux/tests/devices.rs::the_kernel_side_copies_are_not_carried_so_a_copy_falls_back_to_read_and_write"

[[claim]]
id = "c77"
text = "Reads of /dev/urandom, /dev/zero and /dev/null answer as Linux does"
check = "test crates/belljar-hvf/tests/devices.rs::random_zero_and_null_answer_as_linux_does"

[[claim]]
id = "c78"
text = "A world is told of the host's CPUs, at most WORLD_CPUS (4)"
check = "test crates/belljar-hvf/src/mac.rs::a_world_is_told_of_at_most_world_cpus"

[[claim]]
id = "c79"
text = "setitimer keeps a process's real-time timer, getitimer reads the time left, a time of zero stops it, a field out of range is EINVAL, and a timer of processor time goes to the host"
check = "test crates/belljar-linux/tests/timers.rs::a_timer_is_set_read_back_and_stopped"

[[claim]]
id = "c80"
text = "A timer's SIGALRM, with SI_KERNEL, comes at the first call after its time, once for the expiries missed, and its interval sets it again"
check = "test crates/belljar-linux/tests/timers.rs::a_timer_signals_its_process_at_the_first_call_after_its_time_and_runs_again_by_its_interval"

[[claim]]
id = "c81"
text = "A timer cuts short a waiting thread of its process, and fork does not copy it"
check = "test crates/belljar-linux/tests/timers.rs::a_waiting_thread_is_cut_short_by_its_processs_timer"

[[claim]]
id = "c82"
text = "On the hypervisor a timer cuts short a read of a pipe, a sleep and a futex wait, each EINTR after its handler, and an interval timer runs its handler again"
check = "test crates/belljar-hvf/tests/signals.rs::a_timer_cuts_short_a_read_a_sleep_and_a_futex_wait_and_runs_again_by_its_interval"

[[claim]]
id = "c83"
text = "A timer whose SIGALRM is not caught ends the world with 128 + 14"
check = "test crates/belljar-hvf/tests/signals.rs::a_timer_whose_signal_is_not_caught_ends_the_world_with_128_plus_sigalrm"

[[claim]]
id = "c84"
text = "A world is told no more processors than its ceiling, and the platform's count when the ceiling is above it"
check = "test crates/belljar-hvf/tests/heap.rs::a_world_is_told_of_its_memory_ceiling_and_its_processors"

[[claim]]
id = "c85"
text = "openat2 and fchmodat2 are ENOSYS, so a program falls back to openat and fchmodat"
check = "test crates/belljar-linux/tests/devices.rs::openat2_and_fchmodat2_are_not_there_so_a_program_falls_back"

[[claim]]
id = "c86"
text = "tee is EINVAL, as on a descriptor that is not a pipe, so dash's read takes its line a byte at a time"
check = "test crates/belljar-linux/tests/devices.rs::tee_is_refused_as_on_a_descriptor_that_is_not_a_pipe_so_a_shell_reads_bytes"

[[claim]]
id = "c87"
text = "getitimer cuts the time left to a microsecond as Linux does, and a running timer reads at least 1 µs"
check = "test crates/belljar-linux/tests/timers.rs::the_time_left_is_cut_to_a_microsecond_as_linux_cuts_it"

[[claim]]
id = "c88"
text = "A POSIX timer made as glibc makes it for coreutils' timeout signals SIGALRM with SI_TIMER and its ID at the first call after its time"
check = "test crates/belljar-linux/tests/timers.rs::a_posix_timer_signals_sigalrm_with_si_timer_and_its_id_as_coreutils_timeout_sets_it"

[[claim]]
id = "c89"
text = "A POSIX timer on each supported clock is set by a relative or absolute time, read back with its interval, stopped by zero and deleted, and the old value is given back"
check = "test crates/belljar-linux/tests/timers.rs::a_posix_timer_is_read_back_set_on_each_clock_by_an_absolute_time_stopped_and_deleted"

[[claim]]
id = "c90"
text = "A sigevent names the signal and its value, a thread of the process, or no signal, and with none the signal is SIGALRM with the timer's ID"
check = "test crates/belljar-linux/tests/timers.rs::a_sigevent_names_the_signal_its_value_a_thread_or_no_signal"

[[claim]]
id = "c91"
text = "A sigevent, timer ID, time or clock that Linux refuses is refused with Linux's errno in Linux's order, 16 timers per process then EAGAIN, and a CPU clock goes to the host"
check = "test crates/belljar-linux/tests/timers.rs::a_sigevent_timer_or_clock_that_linux_refuses_is_refused_as_linux_refuses_it"

[[claim]]
id = "c92"
text = "Expiries while a POSIX timer's signal is pending are its overrun, which timer_getoverrun and the siginfo give"
check = "test crates/belljar-linux/tests/timers.rs::expiries_while_a_timers_signal_is_pending_are_its_overrun"

[[claim]]
id = "c93"
text = "fork does not copy POSIX timers and execve deletes them"
check = "test crates/belljar-linux/tests/timers.rs::fork_does_not_copy_posix_timers_and_execve_deletes_them"

[[claim]]
id = "c94"
text = "A POSIX timer whose signal is not caught ends the world with 128 plus its signal"
check = "test crates/belljar-linux/tests/timers.rs::a_posix_timer_whose_signal_is_not_caught_ends_the_world_with_128_plus_its_signal"

[[claim]]
id = "c95"
text = "On the hypervisor a POSIX timer ends a sleeping child as coreutils' timeout does, through a parent waiting in wait4 and rt_sigsuspend"
check = "test crates/belljar-hvf/tests/signals.rs::a_posix_timer_ends_a_sleeping_child_as_coreutils_timeout_does"

[[claim]]
id = "c96"
text = "On the hypervisor a POSIX timer whose SIGALRM is not caught ends the world with 128 + 14"
check = "test crates/belljar-hvf/tests/signals.rs::a_posix_timer_whose_signal_is_not_caught_ends_the_world_with_128_plus_sigalrm"

[[claim]]
id = "c97"
text = "A sibling interrupts a loop without calls and the handler returns with vector and floating-point status preserved"
check = "test crates/belljar-hvf/tests/signals.rs::a_sibling_interrupts_computation_without_a_call"
+++
# Threads, locks and signals in a world

## Context

- A VM has at most 64 vCPUs. A vCPU is made, run and destroyed on one host thread, and `hv_vcpus_exit` stops a vCPU's run from any thread. A vCPU leaves its run only where it is safe to: in the program, or waiting on the host.
- `cargo`, `rustc` and Node start threads with `clone` and `CLONE_THREAD`, join them with the futex, and size their pools by the CPUs `sched_getaffinity` reports. glibc passes `CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD | CLONE_SYSVSEM | CLONE_SETTLS | CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID` and tries `clone3` first. musl adds `CLONE_DETACHED`.
- The sentry's own stack is too deep for a thread's stack to be carved out of the sentry's 2 MiB block when there are 63 threads.
- Timers are checked at calls and waits. BusyBox's `wget`, and programs that set a time limit with `alarm`, set a real-time timer with `setitimer`, which musl's `alarm` calls. GNU coreutils' `timeout` sets a POSIX timer instead (`timer_create` on `CLOCK_REALTIME`, then `timer_settime`), and falls back to `setitimer` only when `timer_create` is refused; glibc's `timer_create` asks for `SIGALRM` by `SIGEV_SIGNAL`, and its `SIGEV_THREAD` asks for `SIGEV_THREAD_ID` and a helper thread that waits in `rt_sigtimedwait`. Host waits must also wake when a signal arrives.
- `cargo` ends a helper thread blocked in `read` of the jobserver's pipe by a `SIGUSR1` handler without `SA_RESTART`, `tgkill`, and the `read` returning `EINTR`. Rust's standard library sets `SIGPIPE` to ignored and installs a `sigaltstack` for each thread. glibc on aarch64 gives `sa_restorer` 0, because the kernel's own arm64 delivery ignores it. `struct sigaction` is `{handler, flags, restorer, mask}`, the mask at offset 24.
- Shells such as dash and bash wait for background commands in `rt_sigsuspend`. On Linux, `rt_sigsuspend`, `ppoll`, `epoll_pwait` and `epoll_pwait2` put their mask in place of the thread's for the wait.
- `cargo` locks its package cache and build folders with `flock`. SQLite keeps its database apart with `fcntl` record locks. Linux has three kinds of lock: `flock` (owned by the open-file description, the whole file), record locks (owned by the process, a byte range, released when the process closes any descriptor of the file or ends) and open-file-description locks (owned by the description, a byte range). `flock` locks never conflict with the other two. Record and open-file-description locks conflict with each other. A record lock is not inherited by a `fork`'s child, and a `flock` lock is shared with it.

## Current State

### Threads

1. **Each thread runs on a vCPU of its own, on a host thread of its own.** The first thread runs on the platform's vCPU, on the caller's thread. Each thread the program starts runs on a kept vCPU ([ADR jup3](2026-12-10-105750-jup3-world-resets-a-kept-platform.md)), and the world waits for every thread to end before its output is taken. A world runs up to 64 threads. One more `clone` is `EAGAIN`, and a failed start frees its slot. The first thread is never freed.
2. **The core decides; the host carries out.** `belljar-linux` keeps the threads by slot: `clone` of a thread, its ID, its end, the futex's checks and timeouts, and the sleeps. What blocks or starts a vCPU is a step the sentry carries out with the host after it has let go of its lock. `Step::Start` (`hvc #5`) gives the slot, the stack and the thread pointer. The new vCPU starts in the program where the parent's call returns, with the parent's 31 registers, `x0` zero, its own stack and thread pointer, and the parent's SIMD registers, `FPCR` and `FPSR` ([ADR jup3](2026-12-10-105750-jup3-world-resets-a-kept-platform.md)). `Step::Wait`, `Step::Wake`, `Step::Sleep` and `Step::ExitThread` use `hvc #6`.
3. **A `clone` is a thread when it shares memory, files, handlers and the thread group** (`THREAD_FLAGS`), with any of glibc's and musl's other flags. A `clone` that does not is a process ([ADR as6z](2026-12-10-184358-as6z-processes-and-programs.md)). `clone3` is `ENOSYS`, and the C library falls back to `clone`. An ID word the program does not map is skipped, as on Linux.
4. **Thread IDs.** `gettid` and `set_tid_address` are the thread's. A thread's `exit` clears its ID word and wakes one waiter on it, which is how a C library joins. The last thread's `exit` ends the world with its status, as `exit_group` does. Any thread's `exit_group` or fault ends the world.
5. **The futex:** `FUTEX_WAIT`, `FUTEX_WAKE` and their `BITSET` forms, private or shared alike. `WAIT` takes a relative timeout on the monotonic clock, `WAIT_BITSET` an absolute one on the clock `FUTEX_CLOCK_REALTIME` names. The sentry checks the word, the alignment, the bitset and the timeout. A word that has already changed is `EAGAIN` without the host, a misaligned address `EINVAL`, an unmapped one `EFAULT`. The priority-inheritance and requeue operations are `ENOSYS`: glibc's mutexes and condition variables use none of them.
6. **The host keeps the waits** in `Crew` (`belljar-hvf/src/crew.rs`), which knows no hypervisor and is tested on every system. A wait reads the word through the tables under the crew's lock, so a wake made after the word changed is never missed. A wake reaches only the waits of its bitset and count. A wait on a changed or unmapped word, or with a timeout, never sleeps for ever.
7. **Sleeps.** `nanosleep` and `clock_nanosleep` (relative or `TIMER_ABSTIME`) sleep on the host for the time left. `sched_yield` is 0, as no thread shares a vCPU. `sched_getscheduler`, `sched_getparam` and `sched_setaffinity` answer as a normal-priority thread whose wish for CPUs is kept by nobody.
8. **The program is told the host's CPUs** (`hw.activecpu`), at most 4 (`WORLD_CPUS`), or fewer when the caller sets a ceiling (`World::cpus`), so it sizes its threads to the machine and to the 64 vCPUs of a world. The ceiling sets what `sched_getaffinity`, `/proc/cpuinfo` and `sysconf` report; the threads are not held to that many at once. A clone goes on with its snapshot's count, and refuses a ceiling. A program sizes its processes and threads by that count: `go build` runs one compile for each, and each compile has threads of its own, so at 15 CPUs a build ran out of threads (`clone` is `EAGAIN`), and at 8 one run in three did (checked 2026-12-14); at 4 none of six did.
9. **A thread's sentry stack is a 2 MiB pool block of its own,** the block `slot` blocks into the sentry's area ([ADR x397](2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md)), reachable only at EL1 and never executable. It is backed when the slot is first used and kept for the slot's next thread. The first thread keeps its stack in the sentry's block.
10. **A program's fault reports its own syndrome** (`ESR_EL1`, not the `hvc` the sentry made), so `Error::GuestFault` says what the program did.
11. **The world's end stops every thread.** The first `exit_group` or fault ends the world in `Crew`. Every wait and sleep returns, no thread starts, and the vCPUs still running are stopped with `hv_vcpus_exit`, every millisecond, until each has left. Each vCPU's loop checks for the end before every run.

### The sentry's lock

12. **The sentry's state is behind one lock,** taken by each call and each fault once the world runs more than one thread. With one thread, no other vCPU runs, and only the caller can start one, so the lock is not taken. A single-threaded world's call pays nothing for the lock. The count is stored with release order before the lock is let go.
13. **A thread learns that no signal is due without the lock.** The sentry keeps `sig_check` (the thread slots to which a signal was sent or whose mask changed) in a word of its caller's as well (`Sentry::with_signal_word(&AtomicU64)`). Each change of `sig_check` stores it there with release ordering. `signal_due` loads it with acquire ordering. A thread whose bit is clear returns `false` without the lock, and one whose bit is set takes the lock and asks. Nothing else reads the word, and the one function that sets `sig_check` keeps both copies. A signal sent after the word was read is the same race as one sent just after the lock was let go: a thread that then waits is cut short by the wake of decision 24.

### A process ends after its threads stop

14. **A process that ends is `Ending` until its other threads have stopped.** `end_process` closes its descriptors, gives its parent's other children to PID 1, releases a `vfork` parent, and records the slots of its other threads. With no other thread it ends at once. Otherwise it is neither reapable nor gone: `wait4` counts it as a child and waits, and a signal does not reach it. The reason is that a thread that keeps running over the memory of an ended process writes into blocks that are another process's.
15. **The caller's stop ends it.** `Sentry::free_slots` frees the slots of the stopped threads and, for each `Ending` process that waited for them, gives its memory back, marks it `Ended` and wakes its parent with `SIGCHLD`. The sentry's caller runs the wakes after `free_slots` as it does after any call. A process a signal ends (`Step::Stop`) follows the same order.
16. **A thread of a process that ended takes no signal.** `signal_due` is false for it, and the thread stops at the host's next stop.
17. **A slot handed to the host to start keeps its place until the host has started it, and the one who ended the process frees it.** The sentry marks the slot as starting when the call returns `Start`, under the lock, so no kill falls between. `free_slots` frees no starting slot. The thread that ended the process waits for the starting slots (a sleep of 50 us on the host, then it tries again) until the host has started the thread. When the host has started a thread, its starter asks whether the process ended meanwhile. If so the host stops the thread, and the starter does no more: it does not free the slot. When the host cannot start a thread, the slot is free and a process that waited for it ends. Only the ender frees the slot, because a slot freed at once is taken again by another process, and a second free from a stale list would then end that process early.

### Signals

18. **State.** A process has its signal actions, 64 of them (handler, flags, restorer, mask), and the signals pending for it. A thread has its mask, the signals pending for it, and its alternate stack. A pending signal keeps the code and the sender's ID of the last send, as a standard signal does not queue. `fork` and `vfork` copy the parent's actions. `execve` resets every caught signal to the default and keeps the ignored ones (and the masks).
19. **Calls.** `rt_sigaction`, `rt_sigprocmask` and `sigaltstack` keep what they are given and read it back. `rt_sigpending`, `kill`, `tkill`, `tgkill` and `rt_sigreturn` are answered. `SIGKILL` and `SIGSTOP` cannot be caught, ignored or blocked. A signal number above 64, or 0 for anything but the existence check of `kill`, is `EINVAL`. `kill` names one process by its ID, the caller's group by `0`, a group by a negative ID ([ADR as6z](2026-12-10-184358-as6z-processes-and-programs.md)), and every process but PID 1 and the caller by `-1`. A process the world does not have is `ESRCH`. A stack that is not a frame is refused by `rt_sigreturn`.
20. **Generation.** A signal whose action is ignored, by `SIG_IGN` or by default (`SIGCHLD`, `SIGURG`, `SIGWINCH`, `SIGCONT`), and which is not blocked, is discarded at once. A blocked one stays pending until it is unblocked. Otherwise it is pending for a thread: for the target of `tgkill`; for a process, the first of its threads that does not block it, else the process. The sender of `SIGCHLD` is the child's end, of `SIGPIPE` the write that found no reader. A write with no reader raises `SIGPIPE`, and `EPIPE` follows unless it is ignored.
21. **Delivery,** at a call return, after a wait or by IRQ from a computing sibling or the caller: the lowest pending signal the thread does not block. A handler gets a frame on the stack (the alternate one for `SA_ONSTACK`), in Linux's aarch64 layout (`rt_sigframe`: `siginfo`, `ucontext` with the saved registers, the old mask and the alternate stack, and a frame record), so `x29` and `x30` give a backtrace. It runs with `x0` the signal, `x1` the `siginfo` and `x2` the `ucontext`, with its mask added to the thread's (and the signal, unless `SA_NODEFER`), and `rt_sigreturn` restores every register and the mask. `SA_RESETHAND` resets the action. The FPSIMD record holds all 32 vector registers, FPCR and FPSR. The host asks the owning vCPU to exit, then raises a virtual IRQ on each entry until the EL0 IRQ vector acknowledges it with HVC 8. EL1 masks IRQs. An interrupted instruction resumes from the saved PC without applying syscall restart rules. The alternate stack must be big enough (the minimum is checked).
22. **A handler returns into code the sentry writes in its frame.** The frame has, above its frame record, 16 bytes of code: `mov x8, #139` and `svc #0`, written as data and made visible to instruction fetch (`Memory::sync_code`). The handler's link register is its address. The program's `sa_restorer` is kept and read back by `rt_sigaction` as given, and never used, as on arm64. A handler is delivered whether `sa_restorer` is 0 or not.
23. **A fatal signal** (the default action of `SIGTERM`, `SIGKILL`, `SIGUSR1` and the rest that terminate) ends the whole process at once, as `exit_group` does, with the wait status of a signal (`WIFSIGNALED`). A signal to another process whose action is fatal ends it from the sender's call, whatever its threads do, so a program that never calls the sentry is still stopped. A process that kills itself ends with the signal. PID 1 is no exception: the program a world runs dies of the signal and the world's exit status is 128 plus the signal. A stop signal does what an ignored one does, as a world has no job control.
24. **A wait is cut short.** A call that would wait (`Sentry::waits`) while a signal is due for its thread is `EINTR` instead. Otherwise the thread is recorded as waiting. A send to a recorded thread tells the host, which sets a flag for the thread's slot, under the lock the waits use, and wakes it. A wait that sees the flag ends at once and clears it, as `EINTR`. A flag sent before the wait begins is not lost, and an interrupt ends one wait or sleep of its thread, once. When a wait ends so and no signal is due after all (it was delivered or blocked meanwhile), a futex wait answers 0, a `Block` is made again, and a sleep waits again for the time left of its own start, so the total never grows. When a signal is due, the call is `EINTR` (decision 25). A poll cut short is `EINTR` and forgets its time.
25. **`EINTR` and restart.** A call cut short by a signal with a handler is `EINTR`: the handler runs first, then the program sees it. With `SA_RESTART`, `read`, `readv`, `write`, `writev`, `wait4`, `flock` and `fcntl`'s lock waits start again after the handler, as on Linux. A sleep, a futex wait and `ppoll` are never restarted by `SA_RESTART`: with a signal due they are `EINTR`, whatever the flag.
26. **A wait mask of its own.** `rt_sigsuspend`, `ppoll`, `epoll_pwait` and `epoll_pwait2` run with the mask the program gives in place of the thread's own (`with_wait_mask`). The thread's own is kept in its signal state (`ThreadSignals::saved`) until the call returns. A call asked again after a wake finds it kept already, so a wait that wakes many times keeps the first. When the call returns and no signal is due, the thread's own mask comes back at once. When one is due, `Sentry::deliver` writes the kept mask into the handler's frame, and the handler runs with the call's mask, its action's and its signal, as on Linux. When the signal that was due is ignored by then, `deliver` gives the mask back itself. A signal already pending that the wait's mask lets through ends the wait at once.
27. **`rt_sigsuspend`** waits as a `poll` with no limit waits ([ADR dpam](2026-12-11-000643-dpam-descriptors-pipes-and-events.md)): a change of a pipe wakes it, and the call is asked again and waits again. Its only answer is `EINTR`. A size other than 8 is `EINVAL`, a mask the program cannot read `EFAULT`. `ppoll`, `epoll_pwait` and `epoll_pwait2` with a mask of size other than 8 are `EINVAL`; a mask of 0 changes nothing.
28. **When two signals are pending at once, the result is the program's.** A child that ends right after it signals its parent raises `SIGCHLD` in its `exit_group`, often before the parent's wait has resumed. A shell may then take its trapped signal and reap the child together. Both results are what Linux allows.
29. **A call that sends no signal pays one test.** `Sentry::signals_active`, a byte, guards the work after every call. A thread is checked only when a signal was sent to it or its mask changed (`sig_check`). The signal state of the processes is kept apart from the process table.
30. **A process's timers.** `setitimer` and `getitimer` keep one `ITIMER_REAL` timer for each process, and `timer_create`, `timer_settime`, `timer_gettime`, `timer_getoverrun` and `timer_delete` keep up to 16 POSIX timers more, all on the world's monotonic clock, each with its interval. A time of zero stops a timer, and its interval with it. `fork` copies none of them; `execve` keeps the `ITIMER_REAL` timer and deletes the POSIX timers, as on Linux. A timer's signal comes at the first call any thread of the world makes after its time, and a thread that waits on the host (a `Block`, a wait on links, a futex wait or a sleep) waits no longer than the world's next timer, which the sentry keeps in a word the waiting thread reads without the lock. The thread the timer woke fires it under the lock, and a wait that finds no signal due goes on for what is left of its own limit, so a timer cuts a wait short as a signal sent to it does (decision 24). A timer whose signal is not caught ends its process from the thread that takes it. Each call follows Linux:
    - **`setitimer`, `getitimer`:** `SIGALRM` with `SI_KERNEL`; the time left is cut to a microsecond as Linux cuts it, and is at least 1 µs while the timer runs, so a running timer never reads as stopped. A field out of range is `EINVAL`, and no new value stops the timer. Expiries missed while nothing called are one signal, as a standard signal does not queue.
    - **Clocks of `timer_create`:** `CLOCK_REALTIME`, `CLOCK_MONOTONIC`, `CLOCK_BOOTTIME` and `CLOCK_TAI`. An absolute time (`TIMER_ABSTIME`) is read on the timer's clock, the wall clock for the real-time and TAI clocks (decision 7). The coarse and raw clocks, the alarm clocks and a clock of a descriptor are `ENOTSUP`, as Linux refuses them; any other clock number is `EINVAL`.
    - **The `sigevent`:** none gives `SIGALRM` with the timer's ID as its value; `SIGEV_SIGNAL` a signal of 1 to 64 and the given value, to the process; `SIGEV_THREAD_ID` the same to a thread of the process, and a signal whose thread has ended is dropped; `SIGEV_NONE` no signal, its time still read back. `SIGEV_THREAD` is taken as `SIGEV_SIGNAL`, as the kernel takes it. Anything else is `EINVAL`. The signal carries `SI_TIMER`, the timer's ID and its overrun.
    - **Overrun:** expiries while the timer's signal is still pending add to its overrun, which `timer_getoverrun` reads, up to `INT_MAX`; a new signal starts again from the expiries missed since the last.
    - **Errors in Linux's order:** `EAGAIN` when a process has 16, `EFAULT` for a `sigevent`, a time or an ID the program cannot read or write, `EINVAL` for a bad ID, flag or time. A refused `timer_create` takes no ID. A timer ID is an `int`: the high half of the register is not read.
    - **Not counted:** the timers of a process's processor time, `ITIMER_VIRTUAL`, `ITIMER_PROF`, and a POSIX timer on `CLOCK_PROCESS_CPUTIME_ID`, `CLOCK_THREAD_CPUTIME_ID` or another CPU clock: their call goes to the host, which names it as a call the world lacks.
31. **Synchronous signal waits.** `rt_sigtimedwait` consumes one matching pending signal, preferring the calling thread, with its optional siginfo. A blocked signal can wake its waiter without handler delivery. The relative deadline survives spurious wakes. The existing pending bits still coalesce repeated signals of the same number. The glibc `SIGEV_THREAD` timer helper uses this path. Delivery otherwise still needs a call or wait. Faults such as `SIGSEGV` still end the world. `rt_tgsigqueueinfo`, `signalfd`, remaining interrupted sleep time, `SA_NOCLDWAIT` and `SA_NOCLDSTOP` remain unsupported.
32. **The signal checks keep the walk within its gate** ([ADR zyq4](2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md)).

### What a call's arguments mean

33. **A forwarded call is written into the frame.** When a step is `Forward { nr, args }`, the sentry writes `nr` into `x8` and the six arguments into `x0` to `x5` first, so the host answers the call the sentry chose: `getrandom` for a read of `/dev/urandom`, a write to descriptor 1 or 2 for a write to a duplicate of them. `/dev/zero` and `/dev/null` answer as on Linux.
34. **A call is a call on a device only when its first argument is a descriptor.** `read`, `pread64`, `write`, `pwrite64`, `writev`, `lseek`, `fstat`, `newfstatat`, `getdents64` and `ioctl` are. `mmap`, `brk` and the rest are not, so `mmap(NULL, …)` with a device on descriptor 0 is not a call on that device. `ioctl` on a device is `ENOTTY` (none is a terminal). `mmap` of a device descriptor is `ENODEV`.
35. **A descriptor argument is an `int`.** At the entry of a call, the low 32 bits of each argument that is a C `int` are sign-extended: the first of the calls on a descriptor or with a `dirfd` (`close`, `read`, `write`, `openat`, `unlinkat`, `newfstatat`, `statx`, `getdents64`, `fcntl`, `ioctl`, `wait4`, `kill`, and the like), the second of `dup3`, `tgkill` and `symlinkat`, the third of `linkat`, `renameat` and `renameat2`. So `AT_FDCWD` (-100) with the upper 32 bits zero is still the working folder. The calls are one bit each in a table, so a call pays two shifts and two tests.
36. **`ioctl` on a pipe, a socket and a standard stream** answers `FIONBIO` (the description's non-blocking flag is set from the `int` the argument points to), `FIOCLEX` and `FIONCLEX` (close-on-exec of the descriptor), as well as `FIONREAD`.
37. **`copy_file_range`, `sendfile` and `splice` are `ENOSYS`:** a program that copies falls back to `read` and `write`. **`openat2` and `fchmodat2` are `ENOSYS`** too, as on a kernel before 5.6 and 6.6, so a program that opens with `openat2`, such as GNU tar as it extracts, falls back to `openat`, and the C library changes a mode without following a link by a descriptor of its own. **`tee` is `EINVAL`,** as Linux gives for a descriptor that is not a pipe, since no pipe of a world gives its bytes without taking them: dash's `read` builtin, which peeks at a pipe with `tee`, then reads its line a byte at a time. Every other unknown call stays fatal (deny by default). Making `ENOSYS` the answer for all of them is a policy change that is the owner's.

### File locks between a world's processes

38. **One table of locks for a world,** outside the sentry, in the table of processes its caller gives `Sentry::new` ([ADR as6z](2026-12-10-184358-as6z-processes-and-programs.md)), so the sentry stays small to make and a static of the table is still all zeroes. It holds up to 128 locks (`LOCKS`), packed at its start: a world's start sets its count to 0 and clears nothing else. Each lock names its file, its first and last byte, its kind and owner (a description for `flock` and open-file-description locks, a process for record locks) and whether it is a write lock. A lock that would need a 129th entry is `ENOLCK`, while a lock that joins two neighbours and needs no new entry still succeeds.
39. **A file is named by its entry number,** the `st_ino` that `fstat` gives: the image's number for an image entry, which a layer keeps, and the layer's for a new one. So a file opened twice, or once before and once after a change of the layer, is one file to its locks. A pipe is named by its index, a standard stream by its number, and a socket's end, a device, an event counter and an epoll set by their description.
40. **Linux's rules for each call:**
    - `flock`: `LOCK_SH`, `LOCK_EX` and `LOCK_UN`, with `LOCK_NB`; any other is `EINVAL`. A description that holds the other kind of lock converts it as Linux does: the old lock goes first, then the new one is asked for, so a conversion that must wait, or is refused with `LOCK_NB`, leaves the file unlocked by it. A conflict with `LOCK_NB` is `EAGAIN` (`EWOULDBLOCK`).
    - `F_SETLK`, `F_SETLKW`, `F_OFD_SETLK`, `F_OFD_SETLKW`: `struct flock`'s `l_type` (`F_RDLCK`, `F_WRLCK`, `F_UNLCK`), `l_whence` (from the start, the description's offset or the file's end), `l_start` and `l_len` (0 to the end of the file, negative before `l_start`). The range is worked out as Linux's `flock_to_posix_lock` does: a start before 0 is `EINVAL`, a range past the largest offset `EOVERFLOW`. A read lock needs a description open for reading, a write lock one open for writing, or it is `EBADF`. Setting a lock replaces the owner's own locks over the range, splitting them where it falls inside one, and joins it with the owner's locks of the same kind that touch it. `F_UNLCK` cuts the range out of them. A conflict is `EAGAIN` for `F_SETLK`. A downgrade to a read lock lets a reader in.
    - `F_GETLK` and `F_OFD_GETLK` write the first lock that conflicts, from the start, with its range, kind and `l_pid` (the owner's PID for a record lock, -1 for an open-file-description lock), or set `l_type` to `F_UNLCK` and leave the rest. `F_UNLCK` asked for is `EINVAL`. An open-file-description command with an `l_pid` other than 0 is `EINVAL`.
41. **A lock that must wait waits on a wait word of its own,** the lock word, placed after the processes' words and before the poll word, so the host needs no change. The call is `Step::Block` on it, and is asked again after a wake, as a pipe's read is. Any lock that goes or shrinks moves the word on and wakes its waiters after the call. Each asks again, and the first to find the range free takes it. A wait for a lock is cut short by a signal as every wait is (decision 24).
42. **A record lock that would close a cycle is `EDEADLK`.** Before a process waits for a record lock another process holds, the sentry follows what that process waits for, as Linux's `posix_locks_deadlock` does. If the chain comes back to the caller, the call is `EDEADLK`. Each thread slot keeps the process it waits for while it waits for a record lock, set when its wait is a `Step::Block` and cleared by any other wait, and every waiter's is cleared when a lock goes. `flock` and open-file-description locks have no such check, as on Linux.
43. **Locks are released when Linux releases them.** A description's `flock` and open-file-description locks go when its last descriptor closes, however it closes (`close`, `dup3` over it, close-on-exec, the end of a process). A process's record locks on a file go when it closes any descriptor of that file, and all of them when it ends, which wakes its waiter. A process whose start failed takes no lock of its parent with it.
44. **A world with no lock pays one test** on `close` and on the release of a description: whether the table has any lock.
45. **The test programs' segments each start on a page of their own** (`programs/program.ld` of `belljar-testkit`, up to 64 KiB pages), so the same program runs in a world and on Linux for a comparison. Linux maps a later segment over a page it shares with an earlier one.

## Consequences

- `cargo`, `rustc` and Node can start their threads. A single-threaded world pays nothing for them.
- **The lock serialises the sentry.** A program that makes calls from many threads at once, as `cargo` does, feels it, even for calls that touch no shared state (`getpid`, `gettid`, the clocks).
- Each slot used keeps a 2 MiB pool block for its sentry stack until the world ends. Only the pages touched cost host memory, and the clear zeroes the block.
- Protections are not enforced, so a thread's guard page does not stop an overflow of its stack.
- A parent sees a child that had threads end a little later: after the host stopped them. The sentry's caller must run the wakes after `free_slots`; a caller that does not leaves a parent waiting. A thread that is started and stopped at once runs for a moment before it stops, and a call it makes ends without an answer. A `kill` of a process with a thread being started waits for the host to start it.
- The jobserver of `cargo` works: a thread that waits in `read` is ended by `tgkill`. A shell's `wait`, `wait $!` and a `trap` during a wait run in a world.
- A timer alone does not interrupt a computing program. `SIGSEGV` handlers are accepted but never run.
- Every call pays the signal test, and the walk's gate in decision 32 is the limit on it. A thread that is sent a signal pays more until its next call finds nothing due. The signal word is a second copy of `sig_check`.
- Two processes in a world that lock the same file are kept apart: two `cargo` commands, a SQLite database used by two processes, a `flock` around a command. A program that relies on every lock succeeding waits or is refused.
- A deadlock between two processes waiting for each other's record locks is refused, not a world that hangs. One between `flock` locks, or open-file-description locks, hangs as it does on Linux, until Ctrl-C.
- The locks take 4 KiB of the table of processes (128 locks of 32 bytes, and a byte for each thread slot), in memory that is zero already.
- Every call pays two shifts and two tests for the `int` arguments. A program whose first argument is a descriptor of a device is answered by the device only for the calls that name a descriptor.
- A world's processor ceiling is what it is told, not what it runs: its threads still run on as many cores as the host gives their vCPUs.

## Alternatives considered

- **Tell a program every CPU the host has.** Replaced on 2026-12-14: a program that starts one process for each CPU, with threads of its own, passes the 64 threads of a world.
- **Share a vCPU between threads, with a scheduler in the sentry.** Programs would see the real count, but it is a large change to the sentry and the host's run loop, for a speed that four CPUs already give a build in a world. Rejected for now.

- **The lock always taken.** Rejected: every call of a single-threaded world would pay for it, and it would spend most of the walk's margin to its gate.
- **A lock per part of the state** (descriptors, memory, layer). Rejected: the sentry's state is one `Sentry` whose calls touch several parts, and no measurement shows the split would matter.
- **The waits in the sentry, spinning.** Rejected: a thread that waits would hold a vCPU at full speed, and a wait of seconds would cost a core. The host's wait sleeps.
- **Sentry stacks in the sentry's block.** Rejected: too little room for 63 threads with margin.
- **Threads as host threads sharing one vCPU, switched by the sentry.** Rejected: it serialises every thread on one core and needs a scheduler and timer interrupts in the sentry.
- **`clone3` answered as well.** Not needed: glibc and musl fall back to `clone`.
- **Hold the lock across the stop of an ending process.** Rejected: a vCPU may wait for the lock inside the sentry, where it cannot be stopped.
- **Keep an ending process's memory until the parent reaps, or stop its threads before the call.** Rejected: the parent can reap between the end and the stop, and the host stops threads only after the sentry has decided.
- **The starter of a thread frees the slot when it finds its process ended.** Rejected: the slot is then free while the ender still holds its list, and a stale free ends the process that took the slot.
- **The host remembers a stop for a slot it has not joined.** Rejected: it cannot tell a stop of this thread from one left by an earlier thread in the slot; the sentry knows which.
- **Free the slot at once and refuse the join, or deliver the signal in the right process.** Rejected: the host's join must not call the sentry, and the thread is ending anyway.
- **Periodic interrupts for timers.** The host requests an IRQ on signal delivery. Timer expiry during a computation still needs a source of timed wakeups.
- **Wake a waiter through its futex word.** Rejected: it wakes the other waiters of the word and has no word for a sleep. A flag per slot reaches exactly the thread.
- **Keep every pending signal with its own `siginfo`.** Rejected: a standard signal does not queue.
- **`timer_create` as `ENOSYS`, so that coreutils' `timeout` falls back to `setitimer`.** Rejected: a quiet refusal changes what every other program that sets a POSIX timer does, and a call answered by a guess is what the refusal of unknown calls forbids.
- **POSIX timers without `SIGEV_THREAD_ID`.** Rejected: it is what glibc asks for its `SIGEV_THREAD` timers and costs one thread lookup; the helper thread's `rt_sigtimedwait` stays refused (decision 31).
- **Round the time left of `getitimer` up to a microsecond.** Replaced: Linux cuts it, and a program that sets and reads a timer within a microsecond read back more than it set. The 1 µs floor keeps a running timer from reading as stopped.
- **Read `sig_check` in the sentry's state without the lock.** Rejected: the state is borrowed mutably by the thread that holds the lock, so it would be a data race. One flag for any signal work instead of a bit for each slot is rejected too: a signal to one thread would send every thread through the lock.
- **Keep the program's `sa_restorer` and write a trampoline only when it is 0, or a trampoline page at a fixed address.** Rejected: two paths for one behaviour, or a new mapping in every space. The frame's own code costs 16 bytes of stack.
- **Truncate a descriptor in each place it is read.** Rejected: about thirty places to keep right. The table is one place.
- **`EXDEV` for `copy_file_range`, or `ENOSYS` for every unknown call.** Rejected: `ENOSYS` is what `copy_file_range` is, not carried. A quiet refusal of every unknown call is a policy change.
- **`rt_sigsuspend` alone, or a wait word of its own for it, or giving the mask back in the host at every return.** Rejected: `ppoll` and `epoll_pwait` need the same kept mask, a new word changes the sentry's block and the host's layout for a cheap wake, and a test at every return costs every call.
- **Locks: wait on the poll word.** Rejected: every pipe's change would wake every lock's waiter.
- **Locks: the table in the sentry, `flock` only, or no deadlock check.** Rejected: the sentry's value is built at every world's start; SQLite's record locks would still all succeed; and a cycle Linux refuses would hang a world.
- **Hold a world to its processor ceiling by letting that many vCPUs run at once.** A vCPU that spins in the program, waiting for a thread that holds no turn, would never give its turn up, as no timer reaches the sentry. Rejected until a world can take a thread off its vCPU.
