    use compograph_graph::{FixedNodes, NodeIndex, Positions};
    use compograph_types::Point2;

    use super::style::{confidence_discount, edge_domain};
    use super::*;
    use cce_api::models::{GraphEdge, GraphNode};

    fn node(id: &str, label: &str, kind: &str) -> GraphNode {
        GraphNode {
            id: id.to_string(),
            label: label.to_string(),
            kind: kind.to_string(),
            source_file: format!("src/{label}.rs"),
            source_location: "1:1".to_string(),
            scoped_name: None,
            signature: None,
        }
    }

    fn edge(source: &str, target: &str, relation: &str) -> GraphEdge {
        GraphEdge {
            source: source.to_string(),
            target: target.to_string(),
            relation: relation.to_string(),
            domain: "call".to_string(),
            confidence: "extracted".to_string(),
            call_context: None,
            is_external: false,
            weight: 1.0,
            cfg_condition: None,
            callsite: None,
            edge_id: format!("{source}->{target}:{relation}"),
        }
    }

    #[test]
    fn edges_resolve_through_ids_and_labels() {
        let nodes = [
            node("sym:1", "alpha", "function"),
            node("sym:2", "beta", "method"),
        ];
        // Both spellings resolve to the same pair, so the relation differs to
        // keep them apart; identical relations collapse on purpose.
        let edges = [
            edge("sym:1", "beta", "calls"),
            edge("alpha", "sym:2", "references"),
        ];
        let topology = Topology::from_answer(&nodes, &edges);
        assert_eq!(topology.nodes().len(), 2);
        assert_eq!(topology.edges().len(), 2);
        for edge in topology.edges() {
            assert_eq!(edge.source, 0);
            assert_eq!(edge.target, 1);
        }
    }

    #[test]
    fn dangling_and_duplicate_edges_are_dropped() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
        ];
        let edges = [
            edge("a", "b", "calls"),
            edge("a", "b", "calls"),
            edge("a", "missing", "calls"),
        ];
        let topology = Topology::from_answer(&nodes, &edges);
        assert_eq!(topology.edges().len(), 1);
    }

    #[test]
    fn degrees_count_a_self_loop_once() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
        ];
        let edges = [
            edge("a", "a", "recurses"),
            edge("a", "b", "calls"),
            edge("b", "a", "calls"),
        ];
        let topology = Topology::from_answer(&nodes, &edges);
        // The self loop touches its node once, so `alpha` counts three.
        assert_eq!(topology.degrees(), vec![3, 2]);
    }

    #[test]
    fn opposite_edges_are_kept_apart() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
        ];
        let edges = [edge("a", "b", "calls"), edge("b", "a", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        assert_eq!(topology.edges().len(), 2);
        assert_eq!(topology.degrees(), vec![2, 2]);
    }

    #[test]
    fn every_layout_positions_every_node() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
        ];
        let edges = [edge("a", "b", "calls"), edge("b", "c", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        for kind in LayoutKind::ALL {
            let positions = kind.compute(&topology, &Positions::new(), &FixedNodes::new());
            assert_eq!(positions.len(), 3, "{:?} dropped a node", kind);
            for point in positions.values() {
                assert!(point.x.is_finite() && point.y.is_finite());
            }
        }
    }

    #[test]
    fn grid_layout_is_deterministic() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
        ];
        let edges = [edge("a", "b", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        assert_eq!(
            LayoutKind::Grid.compute(&topology, &Positions::new(), &FixedNodes::new()),
            LayoutKind::Grid.compute(&topology, &Positions::new(), &FixedNodes::new())
        );
    }

    #[test]
    fn hit_test_takes_the_nearest_node_inside_the_tolerance() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
        ];
        let edges = [edge("a", "b", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        let mut positions = Positions::new();
        positions.insert(NodeIndex::new(0), Point2::new(0.0, 0.0));
        positions.insert(NodeIndex::new(1), Point2::new(200.0, 0.0));

        assert_eq!(
            hit_test(&topology, &positions, Point2::new(2.0, 2.0)),
            Some(0)
        );
        assert_eq!(
            hit_test(&topology, &positions, Point2::new(196.0, 0.0)),
            Some(1)
        );
        assert_eq!(
            hit_test(&topology, &positions, Point2::new(90.0, 0.0)),
            None
        );
    }

    #[test]
    fn fit_camera_brings_every_node_inside_the_viewport() {
        let mut positions = Positions::new();
        positions.insert(NodeIndex::new(0), Point2::new(-800.0, -400.0));
        positions.insert(NodeIndex::new(1), Point2::new(800.0, 400.0));

        let mut camera = compograph_render::Camera::new(Point2::ZERO, 1.0);
        let viewport = compograph_types::Vec2::new(600.0, 400.0);
        assert!(fit_camera(&mut camera, &positions, viewport, 24.0));
        for point in positions.values() {
            let screen = camera.world_to_viewport(viewport, *point);
            assert!(
                screen.x >= 0.0 && screen.x <= 600.0,
                "x {} escaped",
                screen.x
            );
            assert!(
                screen.y >= 0.0 && screen.y <= 400.0,
                "y {} escaped",
                screen.y
            );
        }
    }

    #[test]
    fn fit_camera_keeps_the_view_when_there_is_nothing_to_fit() {
        let mut camera = compograph_render::Camera::new(Point2::new(5.0, 5.0), 2.0);
        let (center, zoom) = (camera.center, camera.zoom);
        assert!(!fit_camera(
            &mut camera,
            &Positions::new(),
            compograph_types::Vec2::new(100.0, 100.0),
            8.0
        ));
        assert_eq!(camera.center, center);
        assert_eq!(camera.zoom, zoom);
    }
    #[test]
    fn capping_keeps_hubs_and_drops_edges_crossing_the_cut() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
        ];
        let edges = [
            edge("a", "b", "calls"),
            edge("a", "c", "calls"),
            edge("b", "c", "calls"),
        ];
        let topology = Topology::from_answer(&nodes, &edges);
        let (capped, dropped) = topology.capped(2);
        assert_eq!(dropped, 1);
        assert_eq!(capped.nodes().len(), 2);
        // `alpha` and `beta` have equal degree, so the stable order keeps
        // them and the edge through the dropped `gamma` disappears.
        assert_eq!(capped.edges().len(), 1);
        assert!(capped.nodes().iter().any(|node| node.label == "alpha"));
    }

    #[test]
    fn limit_clamp_keeps_the_ceiling_usable() {
        assert_eq!(clamp_limit(200), 200);
        assert_eq!(clamp_limit(0), MIN_GRAPH_NODES);
        assert_eq!(clamp_limit(10), MIN_GRAPH_NODES);
        assert_eq!(clamp_limit(50), 50);
        assert_eq!(clamp_limit(2000), 2000);
        assert_eq!(clamp_limit(9999), MAX_GRAPH_NODES);
    }

    #[test]
    fn kind_short_names_reuse_the_palette_slots() {
        assert_eq!(kind_short_name("function"), "callable");
        assert_eq!(kind_short_name("instance_method"), "callable");
        assert_eq!(kind_short_name("Trait"), "contract");
        assert_eq!(kind_short_name("struct"), "type");
        assert_eq!(kind_short_name("Class"), "type");
        assert_eq!(kind_short_name("const"), "value");
        assert_eq!(kind_short_name("module"), "container");
        assert_eq!(kind_short_name("something_new"), "node");
    }

    #[test]
    fn confidence_discount_halves_weak_evidence() {
        assert_eq!(confidence_discount("extracted"), 1.0);
        assert_eq!(confidence_discount("EXTRACTED"), 1.0);
        assert_eq!(confidence_discount("inferred"), 0.5);
        assert_eq!(confidence_discount("external"), 0.5);
        assert_eq!(confidence_discount(""), 0.5);
    }

    #[test]
    fn confidence_style_fades_with_weaker_evidence() {
        let (strong_opacity, strong_width) = confidence_style("extracted");
        let (mid_opacity, mid_width) = confidence_style("inferred");
        let (weak_opacity, weak_width) = confidence_style("external");
        assert!(strong_opacity > mid_opacity);
        assert!(mid_opacity > weak_opacity);
        assert!(strong_width >= mid_width);
        assert!(mid_width >= weak_width);
    }

    #[test]
    fn communities_separate_two_cliques() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
            node("d", "delta", "function"),
        ];
        let edges = [
            edge("a", "b", "calls"),
            edge("a", "c", "calls"),
            edge("b", "c", "calls"),
            edge("a", "d", "calls"),
        ];
        // `delta` hangs off `alpha` by one edge while the other three form
        // a triangle, so propagation keeps the triangle together.
        let topology = Topology::from_answer(&nodes, &edges);
        let assignment = topology.communities();
        assert_eq!(assignment.len(), 4);
        assert_eq!(assignment[0], assignment[1]);
        assert_eq!(assignment[0], assignment[2]);
    }

    #[test]
    fn communities_are_deterministic() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
        ];
        let edges = [edge("a", "b", "calls"), edge("b", "c", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        assert_eq!(topology.communities(), topology.communities());
    }

    #[test]
    fn fingerprint_matches_identical_answers() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
        ];
        let edges = [edge("a", "b", "calls")];
        let first = Topology::from_answer(&nodes, &edges);
        let second = Topology::from_answer(&nodes, &edges);
        assert_eq!(first.fingerprint(), second.fingerprint());
        let other = Topology::from_answer(&nodes, &[edge("b", "a", "calls")]);
        assert_ne!(first.fingerprint(), other.fingerprint());
    }

    #[test]
    fn community_hub_is_the_highest_degree_member() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
        ];
        let edges = [edge("a", "b", "calls"), edge("a", "c", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        let assignment = topology.communities();
        let summary = topology.community_summary(&assignment);
        assert!(!summary.is_empty());
        let total: usize = summary.iter().map(|info| info.size).sum();
        assert_eq!(total, 3);
        // `alpha` touches both neighbours, so it hubs its community.
        let hub = summary
            .iter()
            .find(|info| info.size == 3)
            .map(|info| info.hub);
        assert_eq!(hub, Some(0));
    }

    #[test]
    fn pins_survive_force_and_hierarchy() {
        assert!(pins_survive_layout(LayoutKind::Force));
        assert!(pins_survive_layout(LayoutKind::Hierarchy));
        assert!(!pins_survive_layout(LayoutKind::Radial));
        assert!(!pins_survive_layout(LayoutKind::Grid));
    }

    #[test]
    fn minimap_hides_for_fitted_default_answers() {
        let mut positions = Positions::new();
        positions.insert(NodeIndex::new(0), Point2::new(0.0, 0.0));
        positions.insert(NodeIndex::new(1), Point2::new(100.0, 50.0));
        let mut camera = compograph_render::Camera::new(Point2::new(50.0, 25.0), 1.0);
        let viewport = compograph_types::Vec2::new(800.0, 600.0);
        fit_camera(&mut camera, &positions, viewport, 24.0);
        assert!(!minimap_visible(&positions, &camera, viewport));
        let zoomed = compograph_render::Camera::new(Point2::new(50.0, 25.0), 20.0);
        assert!(minimap_visible(&positions, &zoomed, viewport));
        assert!(!minimap_visible(&Positions::new(), &camera, viewport));
    }

    #[test]
    fn background_refine_runs_only_for_large_force_answers() {
        assert!(!should_refine_background(0, LayoutKind::Force));
        assert!(!should_refine_background(
            BACKGROUND_REFINE_THRESHOLD,
            LayoutKind::Force
        ));
        assert!(should_refine_background(
            BACKGROUND_REFINE_THRESHOLD + 1,
            LayoutKind::Force
        ));
        assert!(!should_refine_background(2000, LayoutKind::Radial));
        assert!(!should_refine_background(2000, LayoutKind::Grid));
    }

    #[test]
    fn minimap_panel_sits_in_the_bottom_right() {
        let viewport = compograph_types::Vec2::new(800.0, 600.0);
        let panel = minimap_panel_rect(viewport);
        assert_eq!(panel.size.x, MINIMAP_WIDTH);
        assert_eq!(panel.size.y, MINIMAP_HEIGHT);
        assert_eq!(
            panel.origin,
            Point2::new(
                800.0 - MINIMAP_WIDTH - MINIMAP_MARGIN,
                600.0 - MINIMAP_HEIGHT - MINIMAP_MARGIN
            )
        );
    }

    #[test]
    fn minimap_inverse_recovers_the_painted_node() {
        let mut positions = Positions::new();
        positions.insert(NodeIndex::new(0), Point2::new(0.0, 0.0));
        positions.insert(NodeIndex::new(1), Point2::new(100.0, 50.0));
        let viewport = compograph_types::Vec2::new(800.0, 600.0);
        let panel = minimap_panel_rect(viewport);
        let camera = compograph_render::Camera::new(Point2::new(50.0, 25.0), 1.0);
        let view = compograph_render::build_minimap(
            &positions,
            &camera,
            viewport,
            panel,
            MINIMAP_NODE_SIDE,
            MINIMAP_PAD,
        );
        assert_eq!(view.nodes.len(), 2);
        // The thumbnail centre maps back onto the model node within half a
        // thumbnail, so a click on the overview lands the viewport nearby.
        for thumb in &view.nodes {
            let centre = Point2::new(
                thumb.origin.x + thumb.size.x / 2.0,
                thumb.origin.y + thumb.size.y / 2.0,
            );
            let world = minimap_world_at(centre, panel, &positions, MINIMAP_NODE_SIDE, MINIMAP_PAD)
                .expect("mapped node has a world point");
            let model = positions
                .get(&thumb.id)
                .copied()
                .expect("thumbnail maps to a node");
            let tolerance = (thumb.size.x / 2.0 + 1.0).max(2.0);
            assert!(
                (world.x - model.x).abs() <= tolerance && (world.y - model.y).abs() <= tolerance,
                "world {world:?} escaped model {model:?}"
            );
        }
        assert!(
            minimap_world_at(
                Point2::new(0.0, 0.0),
                panel,
                &Positions::new(),
                MINIMAP_NODE_SIDE,
                MINIMAP_PAD
            )
            .is_none()
        );
    }

    #[test]
    fn isolated_nodes_form_only_singletons() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
        ];
        // No edges at all: propagation has nothing to join, so every
        // community is a singleton and the canvas guard hides them all.
        let topology = Topology::from_answer(&nodes, &[]);
        let assignment = topology.communities();
        assert_eq!(assignment.len(), 3);
        let summary = topology.community_summary(&assignment);
        assert_eq!(summary.len(), 3);
        assert!(summary.iter().all(|info| info.size == 1));
        assert!(summary.iter().all(|info| info.size < MIN_COMMUNITY_SIZE));
    }

    #[test]
    fn minimap_inverse_clamps_panel_rim_to_graph_bounds() {
        let mut positions = Positions::new();
        positions.insert(NodeIndex::new(0), Point2::new(0.0, 0.0));
        positions.insert(NodeIndex::new(1), Point2::new(100.0, 50.0));
        let viewport = compograph_types::Vec2::new(800.0, 600.0);
        let panel = minimap_panel_rect(viewport);
        // A press on the empty rim would otherwise map outside the graph
        // and throw the viewport onto empty space.
        let world = minimap_world_at(
            panel.origin,
            panel,
            &positions,
            MINIMAP_NODE_SIDE,
            MINIMAP_PAD,
        )
        .expect("rim point still maps somewhere");
        let graph =
            compograph_render::graph_bounds(&positions, MINIMAP_PAD).expect("graph has bounds");
        assert!(world.x >= graph.origin.x && world.x <= graph.origin.x + graph.size.x);
        assert!(world.y >= graph.origin.y && world.y <= graph.origin.y + graph.size.y);
    }

    /// Manual probe for the synchronous tier budget, not a regression test.
    ///
    /// Wall time depends on machine and profile, so this only prints;
    /// run explicitly on the reference machine and record the numbers.
    #[test]
    #[ignore]
    fn sync_tier_wall_times() {
        for count in [300usize, 800, 2000] {
            let nodes: Vec<GraphNode> = (0..count)
                .map(|i| node(&format!("n{i}"), &format!("label{i}"), "function"))
                .collect();
            let edges: Vec<GraphEdge> = (0..count.saturating_sub(1))
                .map(|i| edge(&format!("n{i}"), &format!("n{}", i + 1), "calls"))
                .collect();
            let topology = Topology::from_answer(&nodes, &edges);
            let start = std::time::Instant::now();
            let positions =
                LayoutKind::Force.compute(&topology, &Positions::new(), &FixedNodes::new());
            eprintln!(
                "sync force: {count} nodes -> {} positions in {:?}",
                positions.len(),
                start.elapsed()
            );
        }
    }

    #[test]
    fn hierarchy_positions_every_node_and_stays_deterministic() {
        let nodes = [
            node("a", "alpha", "function"),
            node("b", "beta", "function"),
            node("c", "gamma", "function"),
        ];
        let edges = [edge("a", "b", "calls"), edge("b", "c", "calls")];
        let topology = Topology::from_answer(&nodes, &edges);
        let first = LayoutKind::Hierarchy.compute(&topology, &Positions::new(), &FixedNodes::new());
        let second =
            LayoutKind::Hierarchy.compute(&topology, &Positions::new(), &FixedNodes::new());
        assert_eq!(first.len(), 3);
        assert_eq!(first, second);
        assert!(pins_survive_layout(LayoutKind::Hierarchy));
        assert!(!pins_survive_layout(LayoutKind::Radial));
        assert!(!pins_survive_layout(LayoutKind::Grid));
    }

    #[test]
    fn domain_mapping_trusts_the_backend_field_first() {
        assert_eq!(edge_domain("call", "whatever"), "call");
        assert_eq!(edge_domain("", "call.direct"), "call");
        assert_eq!(edge_domain("", "dependency.import.named"), "dependency");
        assert_eq!(edge_domain("", "contains"), "structural");
        assert_eq!(edge_domain("", "type_reference"), "reference");
        assert_eq!(edge_domain("", "callback.event"), "template");
        assert_eq!(edge_domain("", "mystery"), "other");
        assert_eq!(domain_tint("call", ""), 0x2563eb);
        assert_eq!(domain_tint("", "dependency.import"), 0x737373);
        assert_eq!(domain_dash("dependency", ""), Some((6.0, 4.0)));
        assert_eq!(domain_dash("reference", ""), Some((2.0, 3.0)));
        assert_eq!(domain_dash("call", ""), None);
    }

    #[test]
    fn weight_width_clamps_to_the_shared_span() {
        assert!((weight_width(0.3) - 1.0).abs() < 1e-3);
        assert!((weight_width(4.0) - 4.5).abs() < 1e-3);
        assert!((weight_width(0.0) - 1.0).abs() < 1e-3);
        assert!((weight_width(99.0) - 4.5).abs() < 1e-3);
        assert!((weight_width(f32::NAN) - 1.0).abs() < 1e-3);
        let mid = weight_width(1.0);
        assert!(mid > 1.0 && mid < 4.5);
    }

    #[test]
    fn edge_attenuation_combines_conditional_and_external() {
        assert!((edge_attenuation("extracted", false, false) - 1.0).abs() < 1e-6);
        assert!((edge_attenuation("extracted", false, true) - 0.45).abs() < 1e-6);
        assert!((edge_attenuation("extracted", true, false) - 0.6).abs() < 1e-6);
        assert!((edge_attenuation("external", true, false) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn node_shapes_follow_the_shared_vocabulary() {
        use compograph_render::NodeShape as Shape;
        assert_eq!(node_shape("function"), Shape::RoundedRect);
        assert_eq!(node_shape("struct"), Shape::Square);
        assert_eq!(node_shape("trait"), Shape::Hexagon);
        assert_eq!(node_shape("variable"), Shape::Ellipse);
        assert_eq!(node_shape("module"), Shape::Octagon);
        assert_eq!(node_shape("external"), Shape::Diamond);
        assert_eq!(node_shape("something_new"), Shape::Pentagon);
    }

    #[test]
    fn search_and_domain_filters_behave() {
        assert!(matches_search("AlphaBeta", ""));
        assert!(matches_search("AlphaBeta", "a"));
        assert!(matches_search("AlphaBeta", "alpha"));
        assert!(matches_search("AlphaBeta", "ALPHA"));
        assert!(!matches_search("AlphaBeta", "zeta"));
        let visible = vec!["call".to_string(), "reference".to_string()];
        assert!(domain_visible("call", "", &visible));
        assert!(!domain_visible("dependency", "", &visible));
        assert!(domain_visible("", "call.direct", &visible));
        assert!(in_highlight_set("sym:1", "alpha", &["alpha".to_string()]));
        assert!(!in_highlight_set("sym:1", "alpha", &["beta".to_string()]));
    }
