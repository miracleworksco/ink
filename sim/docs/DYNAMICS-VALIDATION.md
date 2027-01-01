# Dynamics: validation

What ink-dynamics' answers (DYNAMICS.md) are checked against. Each
test named is a test in this folder, which holds the numbers; a test in
ink-dynamics (validation.rs) fails if a name here is not. The library tests
set their masses, so they check the dynamics apart from mass
measurement; the command-line tests use the masses ink measures.

## Inverse dynamics

Each reference problem is given its exact masses and held to 1e-6 of
its peak, or its reference's printed digits where coarser; the
couplings, to their calculation by hand.

| Case | Reference | Test |
|---|---|---|
| A bar pinned at one end: torque and pin force | closed form | `p1_compound_pendulum` |
| Crank-rocker four-bar at 10 rad/s | closed form | `p3_four_bar` |
| Belt carriage on a motor's line: belt force | closed form | `p4_belt_force` |
| Lead screw lifting 3 kg on a cycloid | closed form | `p5_lead_screw` |
| Self-locking screw holding 30 kg at 10 m/s², 8 mm lead, E = 0.4 and EB = −0.5 | 300 N thrust, zero torque from the nut is feasible, separate shaft torque retained | `a_self_locking_screw_holds_the_nut_but_keeps_the_thrust_and_shaft_load`, `a_load_a_still_screws_friction_may_hold_is_not_called_too_much` |
| The same 30 kg on a 10 N mm motor | E alone at 0.4, 0.45 or 0.5 leaves holding undecided. At E = 0.45 with EB = +0.05 the motor needs at least 19.1 N mm and fails | `holding_depends_on_the_modeled_reverse_efficiency` |
| Static screw torque under the modeled reverse efficiency | −191 to +955 N mm at 300 N and E = 0.4. A 100 N mm guide cap is undecided. With +300 N mm extra shaft load a 50 N mm RMS cap fails | `static_friction_leaves_the_motor_rms_and_guide_torque_open` |
| Stationary screw through a shaft coupling or belt | 300 N thrust, 400 N mm motor and guide caps undecided. The guide stays under 956 N mm with a torque-only shaft. With a 10 N tensioner and 10 mm pulley a 65 N radial cap is also undecided | `a_parked_screws_static_torque_reaches_the_train` |
| 50:1 geared arm, rotor and payload reflected | closed form | `p6_geared_arm` |
| Wheel spinning while it steers | gyroscopic I ω_s Ω | `p8_steered_wheel` |
| Plate turning about its diagonal: bearing couple | closed form | `p9_plate_on_its_diagonal` |
| 3-link chain with a tip wrench | Modern Robotics' values | `p10_modern_robotics_chain` |
| Belt, spur, bevel, rack and screw bearings | by hand | `a_belt_drives_pull_on_its_shafts_by_hand`, `a_spur_gear_pairs_bearings_by_hand`, `a_bevel_pairs_forces_by_hand`, `a_rack_and_pinions_force_by_hand`, `a_lead_screws_thrust_by_hand` |
| Lossy belt | its efficiency | `a_lossy_belt_drives_its_wheel_by_its_efficiency` |

A loop closed by a relation (DYNAMICS.md, Loops) is held to its free
bodies: Newton's and Euler's equations written body by body with every
pin's force unknown, which share nothing with how the model finds them,
each to 1e-9 of the largest force.

| Case | Reference | Test |
|---|---|---|
| Crank-rocker four-bar (P3's, and benchmark 32's): the crank's torque, the closing pin's force, each joint's reaction | nine equations of its free bodies | `a_four_bars_torque_pin_forces_and_reactions_are_its_free_bodies` |
| The same four-bar tilted in space, gravity askew | the same, and its weight across its plane | `a_four_bar_tilted_in_space_is_the_same_loop` |
| Slider-crank at 600 rpm (P2's): torque, wrist pin, rod's force, piston's side load | eight equations of its free bodies | `a_slider_cranks_torque_wrist_pin_and_side_load_are_its_free_bodies` |
| Slider-crank, its rod a link of no mass | the textbook's F / cos β and m g + F tan β | `a_rod_of_no_mass_is_a_pinned_link_with_the_textbooks_force` |
| A lid lifted by a servo's horn and a 31 mm link: the link's force, the hinge's load, the servo's torque | by hand; with the link's mass, nine equations | `a_lid_held_by_a_horn_and_a_pinned_link_is_its_statics_by_hand`, `a_link_with_mass_carries_its_weight_between_its_pins`, `a_lids_bearings_link_and_servo_carry_their_loads_by_hand` |
| A spatial pushrod between two balls (RSSR): its force, the rocker's hinge's six loads, the crank's torque | by hand in three dimensions | `a_spatial_pushrod_between_two_balls_is_its_free_bodies_in_three_dimensions` |
| A dead point, a rod in line with its crank, a redundant loop, a loop that does not close | refused, saying which | `a_dead_point_refuses_its_forces_and_its_effort`, `a_rod_in_line_with_its_crank_is_a_dead_point`, `a_redundant_loop_is_refused_not_shared`, `a_loop_that_does_not_close_is_refused` |
| Each mass source moved by its bound moves the pin's force within its band | the band is their sum | `a_loops_forces_carry_their_masses_bands` |
| A loop closed in speed at one moment and not in acceleration (slides at q and q + L + q²/L, which gather 2v²/L apart; a four-bar's rocker bent square in the crank's angle) | refused there, read where held still | `a_loop_closed_in_speed_alone_at_one_moment_is_refused`, `a_turning_loop_closed_in_speed_alone_at_one_moment_is_refused` |
| A link's line written through a point 2e9 mm along it | the same refusal at every point | `a_links_line_closes_or_not_wherever_along_it_its_point_is` |
| The same line, its point sliding along it at 2e9 mm/s, joining an arm and a block that gather 1 mm/s² apart | the same refusal however it slides | `a_links_line_closes_or_not_however_its_point_slides_along_it` |
| A line 1 mm, then 1e-5 mm, off a pivot, its point at the foot or 2 km along it | read at 1 mm, a dead point at 1e-5 mm, wherever the point is | `a_dead_point_is_the_lines_not_its_points` |
| Two bars on pivots 2⁻¹⁴ mm apart pinned at (1, −1): the pin's forces and each pivot's load | exactly [1, −1] N, each inside its band | `a_pins_reactions_carry_what_its_forces_are_read_to` |
| A line along (1, 1, 0)/√2 through the origin, its point sliding along it at 2⁸⁸ mm/s or written 2⁵² mm along it, joining a turning arm and a block that gathers √2 mm/s² | the same refusal each way | `a_links_line_closes_or_not_however_fast_its_point_slides_along_a_diagonal` |
| A line 1/√2 mm, then 0.53 mm, off a pivot and 566 km long, its point at (0, 1, 0) or 2⁵² mm along it | read at 0.7071 mm, a dead point at 0.53 mm, wherever the point is | `a_links_line_reads_the_same_wherever_along_it_its_point_is_written` |
| That line's moment on its arm's pivot, its force fixed at 1 N by a slide | 0.7071 N mm inside its band, wherever the point is | `a_links_moment_is_its_lines_wherever_along_it_its_point_is_written` |
| A trammel held still only while its two blocks weigh the same | its masses' band has no bound | `a_mass_that_leaves_no_equilibrium_bounds_nothing` |

A carried body's effort leaves out its section's offset round an arc,
about 2|e|/r + (e² + k²)/r² of a wrap's share (e the profile's centre
across the path, k its radius of gyration): 0.1% of a CoreXY belt's.

## Steps

| Case | Test |
|---|---|
| A limit dropping for 0.2 ms, 2e-10 s or 2e-12 s fails at the outage | `a_limits_own_jumps_are_steps` |
| A sprung drive's limit outage, in `ink effort`'s main answer too | `a_sprung_drives_limit_jumps_are_steps_too`, `a_sprung_drives_limit_outage_is_in_its_main_answer` |
| A hex shaft carrying a hub, sprocket and collar decides at 6000 rpm | `a_hub_sprocket_and_collar_riding_a_hex_shaft_decide_at_6000_rpm` |
| A CoreXY Lissajous resolves its rotors' spin | `p16_corexy_lissajous` |
| A motion at the step budget is read as `partial` | `a_loose_motion_is_read_by_every_aggregate_and_says_partial` |

## Modes

Each to 1e-9 against its closed form: `a_belt_axis_rings_at_its_two_mass_frequencies`,
`a_belt_axis_with_an_idler_rings_at_its_three_mass_frequencies`,
`a_rigid_belt_on_a_released_shaft_reflects_its_ratio`,
`a_rigid_line_ties_unequal_masses_together`,
`a_rigid_ratio_reflects_its_inertia`,
`a_joint_supporting_a_springs_end_is_released`,
`a_loop_rings_on_its_drives_stiffness_as_one`,
`modes_refuse_a_link_its_forces_are_refused_for` (two blocks a link
ties, and no modes of a loop its forces are refused for),
`modes_refuse_a_dead_point_where_two_ways_on_have_two_inertias` (an
equal-radius slider-crank where its piston's two branches meet),
`modes_hold_a_pin_between_two_pivots_as_the_triangle_it_is` (pivots at
(0, 0) and (−1, 0) pinned at (1, −1): rigid, and a dead point with the
pin on their line).

A belt's stiffness is the EA a model states. Measured GT2 belts run
−12% to +43% of Gates' figure (RepRap wiki, Belt Compliance Measurement;
Wang et al., Robotics 7:75, 2018). A stepper's holding torque measured
with both phases at a per-phase peak current gives 1/√2 of ink's
stiffness; with one phase at a per-phase RMS current, √2 of it.

## Simulation

| Case | Reference | Test |
|---|---|---|
| Belt carriage at full voltage, hoist, a bar let go at 60° | closed forms, to 1e-6; energy to 1e-7 | `p4_simulated`, `p7_simulated`, `p1_released` |
| Lead screw raised at efficiency 0.49, 0.45, 0.35 | closed form | `a_self_locking_screw_lifts_by_its_efficiency_and_holds_by_friction` |
| Blocks on `th` and `(* 2 th)` fall at 3/5 g | closed form | `a_simulated_def_read_by_several_arguments_moves_them_all` |
| A PD lift on a screw of efficiency 0.9 overshoots, comes back and sticks, held to the bit | by hand: its pull there within EB W to W / E | `a_simulation_holds_by_friction_steps_switches_and_names_negative_inertia`, `a_pd_lift_on_a_lossy_screw_sticks_where_it_overshoots` |
| A self-locking screw holds with no drive over 10 s, lifts past W / E, is driven down below EB W, and let go running down stops and holds | held to the bit; closed forms, to 1e-9 | `a_self_locking_screw_holds_its_load_where_it_is_and_lifts_past_w_over_e`, `a_self_locking_screw_is_driven_down_where_its_inertia_stays_positive` |
| A torque ramped 10 N mm/s lets a held screw go at W / (E c) | closed form: the moment to 2e-8 s, the motion after to 1e-7 | `a_ramp_lets_a_held_screw_go_as_it_passes_what_friction_holds` |
| A swinging torque sticks at each turn and lets go the other way, or past the range turns back without stopping | closed forms: stops to 5 ns, lettings go to 20 ns, places to 1e-8 | `a_swinging_drive_sticks_at_each_turn_and_lets_go_the_other_way`, `a_drive_past_what_friction_holds_at_the_turn_reverses_without_sticking` |
| A held screw on an accelerating carriage lets go as its load outweighs its drive, at g / 3 | closed form of both coordinates, to 1e-7 | `a_held_screw_rides_a_moving_carriage_until_its_load_outweighs_its_drive` |
| The masses' band through a turn and a stop | reruns at a hundredth of each bound: within 2% of them | `the_masses_band_follows_a_motion_through_its_turn_and_its_stop`, `two_coordinates_stopping_at_once_keep_their_masses_bands` |
| A torque W r (1.26 - 0.8 (t - 0.5)^2) passes the 1.25 W r that holds a screw only inside one step | closed form: let go and stopped to 5e-7 s, the motion between to 1e-6 | `a_drive_past_what_holds_it_only_inside_a_step_lets_go_where_it_passes` |
| A speed crossing zero twice between a scan's moments, or early before a small speed at the step's end | its first crossing, to 1e-12 of the step | `a_speed_crossing_zero_twice_between_a_scans_moments_is_met_at_its_first_crossing` |
| A self-locking screw of negative inertia let go stays held on a carriage lifted at 0.2 g | closed form, to 1e-9 | `a_self_locking_screw_stays_held_where_only_the_carriage_under_it_lets_go` |
| A screw driven back at 0.99999 of its nut's unloading, its inertia there -0.1 m r^2 | refused; taken at 0.1 m r^2 and past the unloading | `a_screw_driven_back_is_refused_on_its_negative_inertia_however_near_its_nut_unloads` |
| The masses' band of a held lift let go by a ramp (its rotor and its load apart), and of a screw driven back with 0.1 m r^2 left | reruns at a hundredth of each bound: within 2% of them | `the_masses_band_gives_each_moment_its_own_forcing_from_where_a_held_lift_lets_go`, `the_masses_band_of_a_screw_driven_back_is_by_the_inertia_its_loss_leaves` |
| Two screws on one carriage turning back at one moment | reruns a thousandth of each bound either way: within 1% of each; the same band written either way round; either order of a pair whose orders differ, by hand | `speeds_turning_back_at_one_moment_take_the_masses_band_of_either_order`, `speeds_turning_back_at_one_moment_take_the_order_the_mass_moved_gives_them` |
| A screw held under a sprung payload ringing at 50 Hz | held to the bit | `a_held_screw_stays_put_while_its_sprung_payload_rings` |
| A drive past its range by (x - 0.1)(x - 0.2)(x - 0.6) of a step, its later readings far above its first peak | let go at 0.1 of the step, to 1e-9 of it | `a_drive_passing_what_holds_it_early_in_a_step_lets_go_there_though_it_passes_further_later` |
| Nine self-locking screws at rest beside the carriage and its held screw (eleven at rest) | the same motion, closed form to 1e-9 | `screws_at_rest_beside_a_mechanism_are_no_part_of_the_search_for_how_its_own_are_held` |
| A screw on a carriage with no load on its nut, the inertia its loss leaves positive to either side (c = -0.5, 2.5) and not in a column of each | taken: no acceleration; each side's slope whole, by hand | `a_screw_on_a_carriage_with_no_load_on_its_nut_keeps_the_motion_either_way_of_its_loss_allows`, `the_slope_where_the_ways_power_passes_change_is_read_whole_to_either_side` |
| The masses' band of a payload two opposed screws keep still, of a screw lowering a load within 0.3 of its mass's bounds of unloading, and of a rotor under a quadratic pulse of torque taken in one step | reruns at a hundredth of each bound: within 2% of them | `the_masses_band_takes_a_payload_two_opposed_screws_keep_still_by_what_its_weight_loses_in_them`, `the_masses_band_of_a_screw_near_unloading_is_by_the_way_power_passes_it_there`, `the_masses_band_follows_a_pulse_of_torque_one_step_takes_whole` |
| A drive past its range by 1 at an eighth of a step, known there to 0.014, the step's last reading (or its first) known only to 16 | let go where it first passes, to 1e-9 of the step | `a_drive_passing_what_holds_it_inside_a_step_is_not_hidden_by_another_readings_rounding` |
| Two rigs apart, each a screw of E = 0.4 lowering at speed on a carriage at rest that must be let go for it to balance, and nine lifts at rest beside them | closed form, to 1e-9: each screw at 1.55 / 2.9 of free fall, each carriage at g / 2 | `two_mechanisms_apart_each_let_go_their_own_carriage_whatever_the_other_has_yet_to` |
| Two loads, x + y and x + 2 y, changing sign at one point, an acceleration costing -0.425 along one motion only between their two changes | all four sides read, each whole, by hand; not taken as the only balance | `loads_changing_sign_together_are_read_to_every_side_of_them_not_only_along_the_accelerations_axes` |
| The payload two opposed screws keep still, written where it stays, its mass not measured | the band unknown, saying why | `a_payload_two_opposed_screws_keep_still_and_no_one_measured_leaves_the_masses_band_unknown` |
| A screw lowering at free fall, its nut carrying nothing: a rotor a hundredth of its bounds heavier or lighter moves its speed seven times apart (reruns, within 2%) | the band unknown, saying why | `the_masses_band_is_given_up_where_a_nut_carries_nothing_and_the_masses_move_the_motion_two_ways` |
| A slider kept still on a base accelerating by 1e5 t (1 - t) (t - 1/2)^2 mm/s^2, by a force to match: no motion, and its mass forced between the ends and middle of the span | reruns at a hundredth of each bound: within 2% of them; its speed's band twice its place's at the end, to 1e-3 | `the_masses_band_follows_a_pulse_that_is_zero_at_a_steps_ends_and_its_middle` |
| Two speeds turning back at one moment, the mass moving the speed of one alone | by hand: the other turns at the moment itself, the band of a third 1 | `a_turn_the_mass_does_not_move_the_speed_of_is_at_the_moment_itself` |
| Three couplings in a row, each one's loss feeding the next one's load, the middle one on a written joint | by hand: the simulated coordinates at its two ends are one group; two mechanisms on one written base are two | `a_loss_fed_through_a_written_joints_coupling_joins_the_coordinates_at_its_two_ends` |
| Two loads, x + y and x + (1 + 5e-8) y, changing sign at one point, an acceleration costing -0.5 along one motion only in the wedge between their two changes | not read to every side, and not taken as the only balance; one plane (no tilt) read whole and taken; planes 1e-3 apart read to all four sides and refused, by hand | `two_changes_of_sign_nearer_than_a_probe_tells_apart_are_not_taken_for_one` |
| A payload no one measured standing on a lossless screw of its own, held where it is written, beside a lift on a lossy screw | the lift's band as with no payload there, to 1e-9 | `a_payload_no_one_measured_standing_beside_a_lift_leaves_the_lifts_band_its_own` |
| A nut's load 1e-9 short of its change of sign, every share of a mass's bounds toward their far side crossing it | by hand: the slope on the load's own side, read away from the far side; on the screw, a load lifted by its weight and a millionth of its mass's bounds: the band the closed form's to 1e-3, and a rerun's a hundredth of the bounds lighter within 2% | `a_mass_whose_every_move_one_way_crosses_a_loads_change_of_sign_is_read_the_other_way`, `the_masses_band_of_a_screw_a_millionth_of_its_bounds_from_unloading_is_read_on_its_own_side` |
| A slider kept still on a base accelerating by 1e3 (120 (t - 1/2)^2 + (t - 1/2)^4 + 1/80) mm/s^2, by a force to match: a forcing one step takes whole at its end, the quintic through its ends none of it at the middle | closed form: its acceleration's band at each step's middle to 2e-3, at the span's middle within a tenth; its place's band half its speed's at the end, to 1e-6 | `the_masses_band_kept_over_a_step_is_the_forcing_at_its_middle_too` |
| A four-bar released from rest swings as its free bodies with no torque on the crank | Runge-Kutta on the free bodies, to 1e-6 rad over 0.6 s | `a_released_four_bar_swings_as_its_free_bodies` |
| A four-bar pushed to where its coupler and rocker come into line stops, saying it is a dead point | its limit, 91.8° | `a_simulation_stops_at_a_loops_dead_point` |
| A slider-crank coasting, its rod's force none, stops where the rod stands across the slide | 90°, at 1/3 s | `a_simulation_does_not_step_over_a_dead_point_it_coasts_through` |
| The same loop taken through 90° at 0.45 ms and back at 0.55 ms, inside a 1 ms step whose evaluations all read clear | stops short of 0.45 ms | `a_simulation_does_not_step_over_a_dead_point_crossed_twice_between_two_evaluations` |
| A hoist's cord of efficiency 1/3, its drum commanded the load's own moment: the step by the inertia alone lands where the cord would push | cut back, the load falls at 2g/3 | `a_step_by_the_inertia_alone_that_lands_where_a_cord_pushes_is_cut_back` |
| 1 N for 0.1 s on 1 kg leaves 100 mm/s | impulse | `a_pulse_is_not_stepped_over` |
| Stiff and non-stiff motions cost what their integrator does | step counts | `a_non_stiff_ringing_costs_no_more_than_it_did`, `a_stiff_spring_the_motion_does_not_ring_on_takes_few_steps`, `a_moment_of_stiffness_is_stepped_past` |
| The masses' band against reruns at each moment's bounds | within 13% | `the_masses_band_is_what_each_measured_moment_moves_the_motion_by` |
| A mass on a spring rings at its mode, energy to 1.5e-5 | closed form | `a_mass_on_a_spring_rings_at_its_mode_and_keeps_its_energy` |
| A belt axis stepped 1.8° follows its two masses | closed form, to 9e-6 mm | `a_stepped_belt_axis_follows_its_two_mass_response` |
| A motor drags its sprung carriage behind | closed form, to 2e-6 mm | `a_commanded_motor_drags_its_sprung_carriage_behind` |
| A small ringing is kept, whatever the command's origin | closed form | `a_long_arms_small_ringing_is_kept`, `a_step_rings_alike_whatever_its_commands_origin` |
| The following error's band over 1000 periods | measured | `a_long_ringing_stays_within_its_widening_band`, `a_quiet_fast_mode_leaves_the_band_narrow` |

Why the integrator switches between Dormand–Prince and Radau IIA, and
what each costs: ink-dynamics/src/simulate/mod.rs.
