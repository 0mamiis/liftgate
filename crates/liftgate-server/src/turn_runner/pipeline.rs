use super::*;

#[expect(
    clippy::too_many_arguments,
    reason = "internal turn pipeline task owns explicit moved state without an extra heap struct"
)]
pub(super) async fn run_turn_pipeline<B: AcpBackend>(
    backend: Arc<B>,
    initial_lease: SessionLeaseGuard<B>,
    session_reused: bool,
    vision_offload_enabled: bool,
    task_guard: ActiveTaskGuard,
    prompt_blocks: Vec<AcpPromptBlock>,
    mut full_messages: Vec<CanonicalMessage>,
    mut route_meta: TurnRoutingMetadata,
    req: NormalizedTurnRequest,
    web_cfg: WebToolBridgeConfig,
    active_model: ModelId,
    acp_mode: AcpModeId,
    retire_after_turn: bool,
    response_id: String,
    deadline: Instant,
    timeout_secs: u64,
    channel_cap: usize,
    mut spill_store: Option<SpillStore>,
    optimization: OptimizationPolicy,
    events_tx: mpsc::Sender<TurnEvent>,
    cancel: CancellationToken,
) {
    let mut session_id = initial_lease.session_id().clone();
    let mut active_tool_nonce = initial_lease.tool_nonce().to_owned();
    let mut initial_context_used = initial_lease.last_context_used();
    let mut cur_session_reused = session_reused;
    let mut replayed_fresh_worker = false;
    let mut lease = Some(initial_lease);
    let has_xml_tools = !req.client_tools.is_empty();
    let mut cumulative_usage = AcpUsage::default();
    let mut context_usage: AcpUsage;
    let mut final_stop_reason = "end_turn".to_owned();
    let mut current_prompt_blocks = prompt_blocks;

    if vision_offload_enabled
        && session_reused
        && initial_context_used >= LONG_CONTEXT_VISION_OFFLOAD_THRESHOLD_TOKENS
        && current_prompt_blocks
            .iter()
            .any(|b| matches!(b, AcpPromptBlock::Image { .. }))
    {
        match offload_images_via_ephemeral_session(
            &backend,
            &current_prompt_blocks,
            &active_model,
            &acp_mode,
            deadline,
            channel_cap,
            &mut spill_store,
            &cancel,
        )
        .await
        {
            VisionOffloadOutcome::Replaced {
                text_blocks,
                usage,
                image_count,
            } => {
                accumulate_usage(&mut cumulative_usage, usage);
                task_guard.record_vision_offload(image_count);
                current_prompt_blocks = text_blocks;
            }
            VisionOffloadOutcome::FallbackOriginal => {}
            VisionOffloadOutcome::RateLimited(err) => {
                if let Some(old_lease) = lease.take() {
                    old_lease.finish_ephemeral();
                }
                task_guard.fail_with_context(
                    format_error_chain(&err),
                    Some(turn_diagnostics(
                        &route_meta,
                        &req,
                        web_cfg,
                        &[],
                        &full_messages,
                    )),
                );
                let _ = events_tx.send(TurnEvent::Failed(Arc::new(err))).await;
                return;
            }
            VisionOffloadOutcome::Cancelled => return,
        }
    }

    let mut outbound_prompt_bytes = estimate_acp_blocks_bytes(&current_prompt_blocks);
    let mut initial_acp_blocks: Arc<[AcpPromptBlock]> = Arc::from(current_prompt_blocks);

    let mut state = TurnStreamState::new(initial_context_used);
    let mut deferred_soft_cancel_drain: Option<BoxedPromptFuture> = None;
    let mut last_step_started_ms: u64;
    let mut last_suppressed_banners: Vec<String>;
    let last_turn_error: Option<String>;

    'attempt_loop: loop {
        last_step_started_ms = unix_timestamp_ms();
        state.halted_post_tool_runaway = false;
        state.post_tool_spill_buf.clear();
        state.active_streaming_tool = None;
        state.commentary_idle_deadline = None;
        state.truncated_tool_abort = None;

        let reused_existing_worker = cur_session_reused && !replayed_fresh_worker;
        let first_activity_budget =
            acp_first_activity_budget(reused_existing_worker, outbound_prompt_bytes);
        let candidate_first_deadline = Instant::now() + first_activity_budget;
        let mut first_activity_deadline =
            (candidate_first_deadline < deadline).then_some(candidate_first_deadline);

        let (acp_tx, mut acp_rx) = mpsc::channel::<SessionUpdatePayload>(channel_cap);
        let mut parser = IncrementalToolParser::new(&active_tool_nonce, has_xml_tools);
        let mut banner_filter = if has_xml_tools {
            AcpBannerFilter::with_tool_nonce(&active_tool_nonce)
        } else {
            AcpBannerFilter::new()
        };
        let mut filter_out = String::new();

        let prompt_backend = Arc::clone(&backend);
        let prompt_session_id = session_id.clone();
        let step_blocks = Arc::clone(&initial_acp_blocks);
        let mut prompt_fut: BoxedPromptFuture = Box::pin(async move {
            timeout_at(
                deadline,
                prompt_backend.start_prompt(&prompt_session_id, &step_blocks, acp_tx),
            )
            .await
        });

        let mut acp_closed = false;
        let mut prompt_outcome: Option<Result<PromptTurnResult, AcpError>> = None;
        let mut upstream_abort: Option<(UpstreamBannerSignal, String)> = None;
        let mut first_activity_timed_out = false;
        let mut queued_at_deadline = None;

        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    let can_recycle_warm = req.auxiliary_task.is_none()
                        && !retire_after_turn
                        && !state.tainted_session
                        && state.seen_fetch_ids.is_empty()
                        && backend.cancel_prompt_for_reuse(&session_id);
                    if can_recycle_warm
                        && let Some(cancelled_lease) = lease.take()
                    {
                        drop(task_guard);
                        let post_cancel_hash = hash_conversation_state(
                            req.system_instructions.as_deref(),
                            &req.client_tools,
                            web_cfg,
                            cancelled_lease.model_id(),
                            &full_messages,
                        );
                        let alt_pre_cancel_hash = (route_meta.delta_start_index > 0)
                            .then(|| full_messages.get(..route_meta.delta_start_index))
                            .flatten()
                            .map(|prefix| {
                                hash_conversation_state(
                                    req.system_instructions.as_deref(),
                                    &req.client_tools,
                                    web_cfg,
                                    cancelled_lease.model_id(),
                                    prefix,
                                )
                            });
                        let dialogue_hash =
                            hash_dialogue_state(cancelled_lease.model_id(), &full_messages);
                        let mut pending_hashes = vec![post_cancel_hash, dialogue_hash];
                        if let Some(alt_h) = alt_pre_cancel_hash {
                            pending_hashes.push(alt_h);
                        }
                        let pending_guard =
                            cancelled_lease.register_pending_checkin(pending_hashes);
                        let message_count = full_messages.len();
                        let (retained_messages, retained_slots) = if req.retain_response_history {
                            (full_messages, req.developer_slots)
                        } else {
                            (Vec::new(), Vec::new())
                        };
                        let declared_tools = req.client_tools;
                        let approx_ctx = if state.turn_peak_context_used > 0 {
                            state.latest_context_used
                        } else {
                            initial_context_used.saturating_add(
                                u64::try_from(outbound_prompt_bytes / 4).unwrap_or(0),
                            )
                        };
                        tokio::spawn(async move {
                            let _pending = pending_guard;
                            match timeout(Duration::from_secs(5), prompt_fut).await {
                                Ok(Ok(Ok(res))) => {
                                    let prompt_tok = res.usage.total_prompt_tokens();
                                    let cached_tok = res.usage.cached_read_tokens;
                                    let final_ctx = if approx_ctx > 0 && res.usage.total_tokens > 0
                                    {
                                        res.usage.total_tokens.min(approx_ctx.saturating_add(32_768))
                                    } else if res.usage.total_tokens > 0 {
                                        res.usage.total_tokens
                                    } else {
                                        approx_ctx
                                    };
                                    tracing::info!(
                                        session_id = %cancelled_lease.session_id(),
                                        context_tokens = final_ctx,
                                        "drained cancelled turn via session/cancel and preserved warm ACP session in pool"
                                    );
                                    cancelled_lease.commit(CommittedSessionTurn {
                                        post_turn_hash: post_cancel_hash,
                                        alt_post_turn_hash: alt_pre_cancel_hash,
                                        post_turn_dialogue_hash: dialogue_hash,
                                        declared_tools,
                                        last_context_used: final_ctx,
                                        turn_prompt_tokens: prompt_tok,
                                        turn_cached_read_tokens: cached_tok,
                                        message_count,
                                        last_response_id: None,
                                        accumulated_messages: retained_messages,
                                        accumulated_developer_slots: retained_slots,
                                    });
                                }
                                _ => {
                                    cancelled_lease.finish_ephemeral();
                                }
                            }
                        });
                    }
                    return;
                }
                () = sleep_until_opt(state.commentary_idle_deadline), if state.commentary_idle_deadline.is_some() => {
                    if !emit_commentary_boundary_if_needed(&mut state, &events_tx, &cancel).await {
                        return;
                    }
                }
                () = sleep_until_opt(first_activity_deadline), if first_activity_deadline.is_some() => {
                    // Drain only the updates queued at expiry. A metadata flood cannot
                    // extend the deadline, and an already-ready prompt result wins.
                    first_activity_deadline = None;
                    queued_at_deadline = Some(acp_rx.len());
                }
                maybe_upd = acp_rx.recv(), if !acp_closed && queued_at_deadline != Some(0) => {
                    if let Some(upd) = maybe_upd {
                        if let Some(remaining) = &mut queued_at_deadline {
                            *remaining -= 1;
                        }
                        if is_meaningful_acp_step_activity(&upd, &state) {
                            queued_at_deadline = None;
                            first_activity_deadline = None;
                        }
                        if !forward_acp_update(
                            upd,
                            &req,
                            &task_guard,
                            &mut banner_filter,
                            &mut filter_out,
                            Some(&mut parser),
                            &mut state,
                            &events_tx,
                            &cancel,
                        ).await {
                            return;
                        }
                        if state.truncated_tool_abort.is_some() {
                            break;
                        }
                        if banner_filter.take_malformed_retry()
                            || banner_filter.take_transient_retry()
                        {
                            if let Some(open_name) = state.take_open_streamed_tool_name() {
                                state.truncated_tool_abort = Some(open_name);
                                break;
                            }
                            if state.emitted_client_tool {
                                tracing::info!(
                                    "short-circuiting internal ACP post-tool retry banner because XML tool call was already captured"
                                );
                                state.tainted_session = true;
                                state.halted_post_tool_runaway = true;
                            }
                        }
                        if let Some((sig, detail)) = banner_filter.take_signal() {
                            let no_output_yet = state.text_accumulator.is_empty()
                                && state.assistant_parts.is_empty()
                                && !state.emitted_client_tool
                                && state.seen_search_ids.is_empty()
                                && state.seen_fetch_ids.is_empty();
                            if state.has_open_streamed_tool()
                                || no_output_yet
                                || (sig == UpstreamBannerSignal::QuotaExhausted
                                    && !state.emitted_client_tool)
                            {
                                state.active_streaming_tool = None;
                                upstream_abort = Some((sig, detail));
                                break;
                            }
                            state.tainted_session = true;
                            state.halted_post_tool_runaway = true;
                        }
                        if state.halted_post_tool_runaway
                            && let Some(open_name) = state.take_open_streamed_tool_name()
                        {
                            state.halted_post_tool_runaway = false;
                            state.truncated_tool_abort = Some(open_name);
                            break;
                        }
                        if state.halted_post_tool_runaway {
                            if !state.tainted_session
                                && req.auxiliary_task.is_none()
                                && !retire_after_turn
                                && backend.cancel_prompt_for_reuse(&session_id)
                            {
                                let desired_stop = if state.emitted_client_tool {
                                    "tool_use".to_owned()
                                } else {
                                    "end_turn".to_owned()
                                };
                                match timeout(Duration::from_millis(250), &mut prompt_fut).await {
                                    Ok(Ok(Ok(mut res))) => {
                                        res.stop_reason = desired_stop;
                                        prompt_outcome = Some(Ok(res));
                                    }
                                    Ok(Ok(Err(_))) | Ok(Err(_)) => {
                                        state.tainted_session = true;
                                        prompt_outcome = Some(Ok(PromptTurnResult {
                                            stop_reason: desired_stop,
                                            usage: AcpUsage::default(),
                                            error: None,
                                        }));
                                    }
                                    Err(_) => {
                                        deferred_soft_cancel_drain = Some(std::mem::replace(
                                            &mut prompt_fut,
                                            Box::pin(std::future::pending()),
                                        ));
                                        prompt_outcome = Some(Ok(PromptTurnResult {
                                            stop_reason: desired_stop,
                                            usage: AcpUsage::default(),
                                            error: None,
                                        }));
                                        break;
                                    }
                                }
                            } else {
                                state.tainted_session = true;
                                // Client tool or runaway transcript detected: complete turn with
                                // ZERO wait so Claude Code / Codex never hangs waiting on trailing
                                // hallucinated tokens; `lease.finish_ephemeral()` below terminates
                                // the runaway child session in the background.
                                prompt_outcome = Some(Ok(PromptTurnResult {
                                    stop_reason: if state.emitted_client_tool {
                                        "tool_use".to_owned()
                                    } else {
                                        "end_turn".to_owned()
                                    },
                                    usage: AcpUsage::default(),
                                    error: None,
                                }));
                            }
                            break;
                        }
                    } else {
                        acp_closed = true;
                        if prompt_outcome.is_some() { break; }
                    }
                }
                res = &mut prompt_fut, if prompt_outcome.is_none() => {
                    let mapped = match res {
                        Ok(inner_res) => inner_res,
                        Err(_) => Err(AcpError::TurnTimeout { seconds: timeout_secs }),
                    };
                    prompt_outcome = Some(mapped);
                    first_activity_deadline = None;
                    queued_at_deadline = None;
                    if acp_closed { break; }
                }
                () = std::future::ready(()), if queued_at_deadline == Some(0) => {
                    first_activity_timed_out = true;
                    break;
                }
            }
        }

        if !first_activity_timed_out && upstream_abort.is_none() && !state.halted_post_tool_runaway
        {
            while let Ok(upd) = acp_rx.try_recv() {
                if !forward_acp_update(
                    upd,
                    &req,
                    &task_guard,
                    &mut banner_filter,
                    &mut filter_out,
                    Some(&mut parser),
                    &mut state,
                    &events_tx,
                    &cancel,
                )
                .await
                {
                    return;
                }
                if state.truncated_tool_abort.is_some() {
                    break;
                }
                if banner_filter.take_malformed_retry() || banner_filter.take_transient_retry() {
                    if let Some(open_name) = state.take_open_streamed_tool_name() {
                        state.truncated_tool_abort = Some(open_name);
                        break;
                    }
                    if state.emitted_client_tool {
                        tracing::info!(
                            "short-circuiting internal ACP post-tool retry banner because XML tool call was already captured"
                        );
                        state.tainted_session = true;
                        state.halted_post_tool_runaway = true;
                    }
                }
                if let Some((sig, detail)) = banner_filter.take_signal() {
                    let no_output_yet = state.text_accumulator.is_empty()
                        && state.assistant_parts.is_empty()
                        && !state.emitted_client_tool
                        && state.seen_search_ids.is_empty()
                        && state.seen_fetch_ids.is_empty();
                    if state.has_open_streamed_tool()
                        || no_output_yet
                        || (sig == UpstreamBannerSignal::QuotaExhausted
                            && !state.emitted_client_tool)
                    {
                        state.active_streaming_tool = None;
                        upstream_abort = Some((sig, detail));
                        break;
                    }
                    state.tainted_session = true;
                    state.halted_post_tool_runaway = true;
                }
                if state.halted_post_tool_runaway
                    && let Some(open_name) = state.take_open_streamed_tool_name()
                {
                    state.halted_post_tool_runaway = false;
                    state.truncated_tool_abort = Some(open_name);
                    break;
                }
                if state.halted_post_tool_runaway {
                    break;
                }
            }
        }

        if upstream_abort.is_none() && !state.halted_post_tool_runaway {
            filter_out.clear();
            banner_filter.finish(&mut filter_out);
            if let Some((sig, detail)) = banner_filter.take_signal() {
                let no_output_yet = state.text_accumulator.is_empty()
                    && state.assistant_parts.is_empty()
                    && !state.emitted_client_tool
                    && state.seen_search_ids.is_empty()
                    && state.seen_fetch_ids.is_empty()
                    && filter_out.trim().is_empty();
                if state.has_open_streamed_tool()
                    || no_output_yet
                    || (sig == UpstreamBannerSignal::QuotaExhausted
                        && !state.emitted_client_tool
                        && filter_out.trim().is_empty())
                {
                    state.active_streaming_tool = None;
                    upstream_abort = Some((sig, detail));
                }
            }
        }
        last_suppressed_banners = banner_filter.take_suppressed_banners();

        if first_activity_timed_out {
            let stalled_secs = first_activity_budget.as_secs().max(1);
            let can_replay_fresh_worker = reused_existing_worker
                && !replayed_fresh_worker
                && req.auxiliary_task.is_none()
                && !retire_after_turn
                && !full_messages.is_empty();
            if can_replay_fresh_worker
                && let Some(pool_arc) = lease.as_ref().map(|g| Arc::clone(g.pool()))
            {
                let fresh_nonce = gateway_process_tool_nonce();
                let (system_append, initial_tools_spill) =
                    build_session_system_append_with_spill_sink(
                        req.system_instructions.as_deref(),
                        &req.client_tools,
                        web_cfg,
                        &fresh_nonce,
                        &mut spill_store,
                    );
                let outbound_messages = crate::provider_runtime::retain_outbound_media(
                    req.render_message_slice_for_outbound(
                        &full_messages,
                        0,
                        route_meta.distill_harness,
                    ),
                    &optimization,
                );
                if let Ok(fresh_blocks) = build_acp_prompt_plan_with_options(
                    &outbound_messages,
                    &fresh_nonce,
                    true,
                    initial_tools_spill.as_deref(),
                    optimization.strip_billing_noise,
                    &mut spill_store,
                ) {
                    tracing::warn!(
                        stalled_session_id = %session_id,
                        model = %active_model,
                        stalled_secs,
                        message_count = full_messages.len(),
                        "warm `agy acp` session stalled before first token; retiring wedged worker and replaying onto a fresh session"
                    );
                    drop(prompt_fut);
                    let setup_outcome = tokio::select! {
                        biased;
                        () = cancel.cancelled() => None,
                        res = timeout_at(deadline, async {
                            let created = backend.create_session(&system_append).await?;
                            let fresh_lease = SessionLeaseGuard::new_fresh(
                                created.session_id,
                                Arc::clone(&fresh_nonce),
                                active_model.clone(),
                                req.client_tools.clone(),
                                full_messages.len(),
                                pool_arc,
                                Arc::clone(&backend),
                            );
                            configure_new_session(
                                backend.as_ref(),
                                fresh_lease.session_id(),
                                &active_model,
                                &acp_mode,
                                created.modes.current_mode_id.as_deref(),
                            )
                            .await?;
                            Ok::<_, AcpError>(fresh_lease)
                        }) => Some(res),
                    };

                    match setup_outcome {
                        None => {
                            if let Some(old_lease) = lease.take() {
                                old_lease.finish_ephemeral();
                            }
                            return;
                        }
                        Some(Err(_)) => {
                            if let Some(old_lease) = lease.take() {
                                old_lease.finish_ephemeral();
                            }
                            let err = AcpError::TurnTimeout {
                                seconds: timeout_secs,
                            };
                            task_guard.fail_with_context(
                                format_error_chain(&err),
                                Some(turn_diagnostics(
                                    &route_meta,
                                    &req,
                                    web_cfg,
                                    &initial_acp_blocks,
                                    &full_messages,
                                )),
                            );
                            let _ = events_tx.send(TurnEvent::Failed(Arc::new(err))).await;
                            return;
                        }
                        Some(Ok(Err(err))) => {
                            if let Some(old_lease) = lease.take() {
                                old_lease.finish_ephemeral();
                            }
                            let err = upgrade_acp_error(err, &active_model);
                            task_guard.fail_with_context(
                                format_error_chain(&err),
                                Some(turn_diagnostics(
                                    &route_meta,
                                    &req,
                                    web_cfg,
                                    &initial_acp_blocks,
                                    &full_messages,
                                )),
                            );
                            let _ = events_tx.send(TurnEvent::Failed(Arc::new(err))).await;
                            return;
                        }
                        Some(Ok(Ok(fresh_lease))) => {
                            let new_session_id = fresh_lease.session_id().clone();
                            let base_state_hash = hash_conversation_state(
                                req.system_instructions.as_deref(),
                                &req.client_tools,
                                web_cfg,
                                &active_model,
                                &full_messages,
                            );
                            let dialogue_hash = hash_dialogue_state(&active_model, &full_messages);

                            fresh_lease.set_in_flight_hashes(vec![base_state_hash, dialogue_hash]);

                            if let Some(old_lease) = lease.replace(fresh_lease) {
                                old_lease.finish_ephemeral();
                            }
                            session_id = new_session_id;
                            active_tool_nonce = fresh_nonce.to_string();
                            initial_context_used = 0;
                            cur_session_reused = false;
                            replayed_fresh_worker = true;

                            task_guard.bind_session(
                                session_id.as_str(),
                                false,
                                active_model.as_str(),
                            );
                            let has_prior_assistant = full_messages
                                .iter()
                                .any(|m| m.role == CanonicalRole::Assistant);
                            route_meta.routing_strategy = if has_prior_assistant {
                                LowCacheRoutingStrategy::ColdMidConversationRebuild
                            } else {
                                LowCacheRoutingStrategy::ColdNewSession
                            };
                            route_meta.delta_start_index = 0;
                            route_meta.session_turn_index = 1;
                            route_meta.session_idle_ms = None;
                            route_meta.previous_session_context_tokens = 0;
                            route_meta.model_switched = false;
                            route_meta.previous_model = None;
                            route_meta.base_state_hash_hex =
                                format_conversation_hash_hex(&base_state_hash);
                            route_meta.acp_system_append = Some(system_append);
                            route_meta.tools_delta_xml = initial_tools_spill;

                            outbound_prompt_bytes = estimate_acp_blocks_bytes(&fresh_blocks);
                            initial_acp_blocks = Arc::from(fresh_blocks);
                            state = TurnStreamState::new(0);
                            continue 'attempt_loop;
                        }
                    }
                }
            }

            tracing::warn!(
                session_id = %session_id,
                model = %active_model,
                stalled_secs,
                "ACP session produced zero activity before first-token deadline; aborting stalled turn"
            );
            if let Some(old_lease) = lease.take() {
                old_lease.finish_ephemeral();
            }
            let err = AcpError::TurnTimeout {
                seconds: stalled_secs,
            };
            task_guard.fail_with_context(
                format_error_chain(&err),
                Some(turn_diagnostics(
                    &route_meta,
                    &req,
                    web_cfg,
                    &initial_acp_blocks,
                    &full_messages,
                )),
            );
            let _ = events_tx.send(TurnEvent::Failed(Arc::new(err))).await;
            return;
        }

        if let Some((sig, detail)) = upstream_abort {
            if let Some(old_lease) = lease.take() {
                old_lease.finish_ephemeral();
            }
            let err = signal_to_acp_error(sig, &active_model, detail);
            tracing::error!(error = ?err, "aborting ACP prompt immediately due to upstream quota/context/rate-limit/fatal banner");
            task_guard.fail_with_context(
                format_error_chain(&err),
                Some(turn_diagnostics(
                    &route_meta,
                    &req,
                    web_cfg,
                    &initial_acp_blocks,
                    &full_messages,
                )),
            );
            let _ = events_tx.send(TurnEvent::Failed(Arc::new(err))).await;
            return;
        }

        if let Some(aborted_tool) = state.truncated_tool_abort.take() {
            if let Some(old_lease) = lease.take() {
                old_lease.finish_ephemeral();
            }
            let err = AcpError::CorruptedToolCallStream { tool: aborted_tool };
            tracing::error!(error = ?err, "aborting turn immediately due to corrupted in-progress XML tool call");
            task_guard.fail_with_context(
                format_error_chain(&err),
                Some(turn_diagnostics(
                    &route_meta,
                    &req,
                    web_cfg,
                    &initial_acp_blocks,
                    &full_messages,
                )),
            );
            let _ = events_tx.send(TurnEvent::Failed(Arc::new(err))).await;
            return;
        }

        match prompt_outcome {
            Some(Ok(turn_res)) => {
                last_turn_error = turn_res
                    .error
                    .as_ref()
                    .map(|raw| raw.get().trim().to_owned())
                    .filter(|s| !s.is_empty() && s != "null" && s != "{}");

                if !state.halted_post_tool_runaway {
                    if !filter_out.is_empty() && state.truncated_tool_abort.is_none() {
                        state.parsed_buf.clear();
                        parser.feed(&filter_out, &mut state.parsed_buf);
                        if !emit_parsed_items(&req, &task_guard, &mut state, &events_tx, &cancel)
                            .await
                        {
                            return;
                        }
                    }

                    if state.truncated_tool_abort.is_none() {
                        state.parsed_buf.clear();
                        parser.finish(&mut state.parsed_buf);
                        if !emit_parsed_items(&req, &task_guard, &mut state, &events_tx, &cancel)
                            .await
                        {
                            return;
                        }
                    }
                }

                if let Some(aborted_tool) = state.truncated_tool_abort.take() {
                    if let Some(old_lease) = lease.take() {
                        old_lease.finish_ephemeral();
                    }
                    let err = AcpError::CorruptedToolCallStream { tool: aborted_tool };
                    tracing::error!(error = ?err, "aborting turn due to truncated in-progress XML tool call");
                    task_guard.fail_with_context(
                        format_error_chain(&err),
                        Some(turn_diagnostics(
                            &route_meta,
                            &req,
                            web_cfg,
                            &initial_acp_blocks,
                            &full_messages,
                        )),
                    );
                    let _ = events_tx.send(TurnEvent::Failed(Arc::new(err))).await;
                    return;
                }

                accumulate_usage(&mut cumulative_usage, turn_res.usage);
                context_usage = turn_res.usage;
                if !turn_res.stop_reason.is_empty() {
                    final_stop_reason = turn_res.stop_reason;
                }
            }
            Some(Err(err)) => {
                if let Some(old_lease) = lease.take() {
                    old_lease.finish_ephemeral();
                }
                let err = upgrade_acp_error(err, &active_model);
                tracing::error!(error = ?err, "ACP prompt turn failed");
                task_guard.fail_with_context(
                    format_error_chain(&err),
                    Some(turn_diagnostics(
                        &route_meta,
                        &req,
                        web_cfg,
                        &initial_acp_blocks,
                        &full_messages,
                    )),
                );
                let _ = events_tx.send(TurnEvent::Failed(Arc::new(err))).await;
                return;
            }
            None => return,
        }
        break 'attempt_loop;
    }

    if !state.emitted_client_tool && !state.text_accumulator.is_empty() {
        let trailing = std::mem::take(&mut state.text_accumulator);
        if !trailing.trim().is_empty() {
            state.assistant_parts.push(CanonicalPart::Text(trailing));
        }
    }

    let has_non_ws_part = state.assistant_parts.iter().any(|part| match part {
        CanonicalPart::Text(t) => !t.trim().is_empty(),
        CanonicalPart::ToolCall { .. }
        | CanonicalPart::ImageBase64 { .. }
        | CanonicalPart::Reasoning(_)
        | CanonicalPart::SignedThinking { .. }
        | CanonicalPart::RedactedThinking { .. }
        | CanonicalPart::ToolResult { .. } => true,
    });
    let produced_any_output = has_non_ws_part
        || state.emitted_client_tool
        || !state.seen_search_ids.is_empty()
        || !state.seen_fetch_ids.is_empty();

    if !produced_any_output {
        if let Some(empty_lease) = lease.take() {
            empty_lease.finish_ephemeral();
        }
        let recent_stderr = backend.recent_stderr_since(last_step_started_ms);
        let err = build_zero_output_error(
            &active_model,
            &final_stop_reason,
            last_turn_error.as_deref(),
            &last_suppressed_banners,
            &recent_stderr,
        );
        tracing::error!(
            error = ?err,
            "upstream ACP prompt completed with zero assistant output; failing turn instead of returning empty reply"
        );
        task_guard.fail_with_context(
            format_error_chain(&err),
            Some(turn_diagnostics(
                &route_meta,
                &req,
                web_cfg,
                &initial_acp_blocks,
                &full_messages,
            )),
        );
        let _ = events_tx.send(TurnEvent::Failed(Arc::new(err))).await;
        return;
    }

    context_usage = reconcile_turn_context_usage(
        context_usage,
        &state,
        initial_context_used,
        outbound_prompt_bytes,
    );

    // Materialize low-cache diagnostics BEFORE `full_messages` or `req.client_tools` are moved
    // into `SessionPool`, doing zero work when `cumulative_usage` is a healthy cache hit.
    let complete_stop_reason = final_stop_reason.clone();
    let req_auxiliary = req.auxiliary_task;
    let req_prev_resp_id = req.previous_response_id.clone();
    let req_reasoning_effort = req.reasoning_effort;
    let req_sys_inst = req.system_instructions.clone();

    if let Some(final_lease) = lease.take() {
        if retire_after_turn || req.auxiliary_task.is_some() || state.tainted_session {
            final_lease.finish_ephemeral();
            let diag = TurnCompletionDiagnostics {
                routing_strategy: route_meta.routing_strategy,
                delta_start_index: route_meta.delta_start_index,
                session_turn_index: route_meta.session_turn_index,
                session_idle_ms: route_meta.session_idle_ms,
                previous_session_context_tokens: route_meta.previous_session_context_tokens,
                model_switched: route_meta.model_switched,
                previous_model: route_meta.previous_model.as_deref(),
                previous_response_id: req_prev_resp_id.as_deref(),
                prefix_hash_hex: route_meta.prefix_hash_hex.as_deref(),
                base_state_hash_hex: &route_meta.base_state_hash_hex,
                reasoning_effort: req_reasoning_effort,
                web_cfg,
                acp_system_append: route_meta.acp_system_append.as_deref(),
                tools_delta_xml: route_meta.tools_delta_xml.as_deref(),
                outbound_acp_blocks: &initial_acp_blocks,
                messages: &full_messages,
                client_tools: &req.client_tools,
                distill_harness: route_meta.distill_harness,
                developer_slots: &req.developer_slots,
            };
            task_guard.complete_with_diagnostics(
                complete_stop_reason,
                cumulative_usage,
                req_auxiliary.is_none().then_some(diag),
            );
        } else {
            let pre_reply_len = full_messages.len();
            let assistant_msg = CanonicalMessage {
                role: CanonicalRole::Assistant,
                parts: state.assistant_parts,
            };
            let post_hash = hash_conversation_with_reply(
                req_sys_inst.as_deref(),
                &req.client_tools,
                web_cfg,
                final_lease.model_id(),
                &full_messages,
                &assistant_msg,
            );
            let alt_post_hash = compute_merged_text_alt_hash(
                req_sys_inst.as_deref(),
                &req.client_tools,
                web_cfg,
                final_lease.model_id(),
                &full_messages,
                &assistant_msg,
                &state.raw_merged_text,
            );
            let dialogue_hash =
                hash_dialogue_with_reply(final_lease.model_id(), &full_messages, &assistant_msg);
            {
                let pre_reply_slice = full_messages.get(..pre_reply_len).unwrap_or(&[]);
                let diag = TurnCompletionDiagnostics {
                    routing_strategy: route_meta.routing_strategy,
                    delta_start_index: route_meta.delta_start_index,
                    session_turn_index: route_meta.session_turn_index,
                    session_idle_ms: route_meta.session_idle_ms,
                    previous_session_context_tokens: route_meta.previous_session_context_tokens,
                    model_switched: route_meta.model_switched,
                    previous_model: route_meta.previous_model.as_deref(),
                    previous_response_id: req_prev_resp_id.as_deref(),
                    prefix_hash_hex: route_meta.prefix_hash_hex.as_deref(),
                    base_state_hash_hex: &route_meta.base_state_hash_hex,
                    reasoning_effort: req_reasoning_effort,
                    web_cfg,
                    acp_system_append: route_meta.acp_system_append.as_deref(),
                    tools_delta_xml: route_meta.tools_delta_xml.as_deref(),
                    outbound_acp_blocks: &initial_acp_blocks,
                    messages: pre_reply_slice,
                    client_tools: &req.client_tools,
                    distill_harness: route_meta.distill_harness,
                    developer_slots: &req.developer_slots,
                };
                task_guard.complete_with_diagnostics(
                    complete_stop_reason,
                    cumulative_usage,
                    Some(diag),
                );
            }
            full_messages.push(assistant_msg);
            let message_count = full_messages.len();
            let (retained_messages, retained_slots) = if req.retain_response_history {
                (full_messages, req.developer_slots)
            } else {
                (Vec::new(), Vec::new())
            };
            let committed_context_used = if state.turn_peak_context_used > 0 {
                state.latest_context_used
            } else {
                context_usage.total_tokens
            };
            let committed_turn = CommittedSessionTurn {
                post_turn_hash: post_hash,
                alt_post_turn_hash: alt_post_hash,
                post_turn_dialogue_hash: dialogue_hash,
                declared_tools: req.client_tools,
                last_context_used: committed_context_used,
                turn_prompt_tokens: cumulative_usage.total_prompt_tokens(),
                turn_cached_read_tokens: cumulative_usage.cached_read_tokens,
                message_count,
                last_response_id: Some(response_id),
                accumulated_messages: retained_messages,
                accumulated_developer_slots: retained_slots,
            };
            if let Some(pending_fut) = deferred_soft_cancel_drain.take() {
                let pending_guard =
                    final_lease.register_pending_checkin(vec![post_hash, dialogue_hash]);
                tokio::spawn(async move {
                    let _pending = pending_guard;
                    match timeout(Duration::from_secs(5), pending_fut).await {
                        Ok(Ok(Ok(_))) => {
                            final_lease.commit(committed_turn);
                        }
                        _ => {
                            final_lease.finish_ephemeral();
                        }
                    }
                });
            } else {
                final_lease.commit(committed_turn);
            }
        }
    } else {
        task_guard.complete(complete_stop_reason, cumulative_usage);
    }

    let _ = events_tx
        .send(TurnEvent::Completed {
            usage: context_usage,
            stop_reason: final_stop_reason,
        })
        .await;
}
