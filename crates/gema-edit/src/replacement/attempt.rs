//! Un intento de reemplazo sobre una región.

use super::*;

pub(super) fn attempt_replacement(
    doc: &mut Document,
    replacement: &TextReplacement,
    opts: &EditOptions,
    meter: &mut BudgetMeter,
    cache: &mut ScanCache,
) -> Result<Attempt, EditError> {
    let invalid = !valid_region(&replacement.region) || replacement.new_text.is_empty();
    let Some(page_id) = replacement
        .region
        .page
        .checked_add(1)
        .and_then(|page| doc.get_pages().get(&page).copied())
    else {
        return Ok(rejected(
            ReplacementStatus::SkippedInvalidRegion,
            AttemptReport::default(),
        ));
    };
    if invalid {
        return Ok(rejected(
            ReplacementStatus::SkippedInvalidRegion,
            AttemptReport::default(),
        ));
    }
    if !plain_page_geometry(doc, page_id) {
        return Ok(rejected(
            ReplacementStatus::SkippedPageGeometry,
            AttemptReport::default(),
        ));
    }

    let page_index = match cached_page_info(doc, page_id, opts, meter, cache) {
        Ok(page_index) => page_index,
        Err(PageLoadError::Budget(kind)) => return Err(EditError::LimitExceeded(kind)),
        Err(PageLoadError::Content) => {
            return Ok(rejected(
                ReplacementStatus::SkippedContent,
                AttemptReport::default(),
            ))
        }
    };

    let (risks, gaps, semantic_risk) = {
        let page = cached_page_or_reject!(cache, page_index);
        let (risks, gaps) = inspect_page(doc, page_id, replacement, &page.content, meter);
        let semantic_risk = has_semantic_risk(&risks);
        (risks, gaps, semantic_risk)
    };
    if semantic_risk {
        return Ok(Attempt {
            status: ReplacementStatus::SkippedSemantics,
            report: AttemptReport::default(),
            risks,
            gaps,
        });
    }
    // A Form XObject elsewhere on the page is a residual risk, not proof that
    // this selection came from the form. `select_sequence` rejects only an
    // unsupported operation overlapping the selected glyph range.
    let selected = match select_sequence(
        cached_page_or_reject!(cache, page_index),
        &replacement.region,
    ) {
        Ok(Some(selected)) => selected,
        Ok(None) => {
            return Ok(Attempt {
                status: ReplacementStatus::NothingFound,
                report: AttemptReport::default(),
                risks,
                gaps,
            })
        }
        Err(status) => {
            return Ok(Attempt {
                status,
                report: AttemptReport::default(),
                risks,
                gaps,
            })
        }
    };

    let original_text = selected.original_text.clone();
    if replacement
        .expected_text
        .as_ref()
        .is_some_and(|expected| Some(expected) != original_text.as_ref())
    {
        return Ok(Attempt {
            status: ReplacementStatus::SkippedStaleSelection,
            report: AttemptReport {
                original_text,
                ..AttemptReport::default()
            },
            risks,
            gaps,
        });
    }

    let Some(first_glyph) = selected.glyphs.first() else {
        return Ok(rejected(
            ReplacementStatus::NothingFound,
            AttemptReport::default(),
        ));
    };
    if selected_has_actual_text(
        doc,
        page_id,
        &cached_page_or_reject!(cache, page_index).content,
        first_glyph.op_index,
    ) {
        return Ok(Attempt {
            status: ReplacementStatus::SkippedSemantics,
            report: AttemptReport {
                original_text,
                ..AttemptReport::default()
            },
            risks,
            gaps,
        });
    }

    let mut scan = ScanResult::default();
    let order = scan_order(replacement.region.page, doc.get_pages().len() as u32);
    for page_number in order {
        if scan.scanned_pages >= opts.max_scan_pages {
            scan.incomplete = true;
            break;
        }
        let Some(other_id) = doc.get_pages().get(&(page_number + 1)).copied() else {
            continue;
        };
        let other_fonts = match cached_fonts(doc, other_id, cache) {
            Ok(fonts) => fonts,
            Err(PageLoadError::Budget(_)) => {
                scan.incomplete = true;
                break;
            }
            Err(PageLoadError::Content) => {
                scan.incomplete = true;
                continue;
            }
        };
        if !other_fonts
            .values()
            .any(|font| font.key == selected.font_key)
        {
            continue;
        }
        scan.scanned_pages += 1;
        let other_page_index = match cached_page_info(doc, other_id, opts, meter, cache) {
            Ok(page_index) => page_index,
            Err(PageLoadError::Budget(_)) => {
                scan.incomplete = true;
                break;
            }
            Err(PageLoadError::Content) => {
                scan.incomplete = true;
                continue;
            }
        };
        let Some(other_page) = cache.page(other_page_index) else {
            scan.incomplete = true;
            continue;
        };
        inventory_codes(
            &other_page.content,
            &other_page.text,
            &other_fonts,
            &selected.font_key,
            &mut scan.codes,
        );
        if replacement
            .new_text
            .chars()
            .all(|ch| scan.codes.contains_key(&ch))
        {
            scan.complete = true;
            break;
        }
    }
    scan.incomplete |= !scan.complete;
    if !scan.complete {
        return Ok(Attempt {
            status: ReplacementStatus::SkippedNoReusableCode,
            report: AttemptReport {
                original_text,
                scanned_pages: scan.scanned_pages,
                scan_incomplete: scan.incomplete,
                ..AttemptReport::default()
            },
            risks,
            gaps,
        });
    }

    let mut chosen = Vec::new();
    for ch in replacement.new_text.chars() {
        let Some(candidates) = scan.codes.get(&ch) else {
            return Ok(Attempt {
                status: ReplacementStatus::SkippedNoReusableCode,
                report: AttemptReport {
                    original_text,
                    scanned_pages: scan.scanned_pages,
                    scan_incomplete: true,
                    ..AttemptReport::default()
                },
                risks,
                gaps,
            });
        };
        let unique: HashSet<Vec<u8>> = candidates.iter().map(|c| c.bytes.clone()).collect();
        if unique.len() > 1 {
            return Ok(Attempt {
                status: ReplacementStatus::SkippedAmbiguousMapping,
                report: AttemptReport {
                    original_text,
                    scanned_pages: scan.scanned_pages,
                    scan_incomplete: scan.incomplete,
                    ..AttemptReport::default()
                },
                risks,
                gaps,
            });
        }
        chosen.push(candidates[0].clone());
    }

    let Some(context) = selected.glyphs.first() else {
        return Ok(rejected(
            ReplacementStatus::NothingFound,
            AttemptReport::default(),
        ));
    };
    let original_advance = selected_original_advance(
        &cached_page_or_reject!(cache, page_index).content,
        &selected.glyphs,
    );
    if context.font_size.abs() <= f64::EPSILON || context.horizontal_scale.abs() <= f64::EPSILON {
        return Ok(Attempt {
            status: ReplacementStatus::SkippedUnsupportedText,
            report: AttemptReport {
                original_text,
                scanned_pages: scan.scanned_pages,
                scan_incomplete: scan.incomplete,
                ..AttemptReport::default()
            },
            risks,
            gaps,
        });
    }
    let new_advance: f64 = chosen
        .iter()
        .zip(replacement.new_text.chars())
        .map(|(candidate, ch)| {
            (candidate.font_width / 1000.0 * context.font_size
                + context.char_spacing
                + if ch == ' ' { context.word_spacing } else { 0.0 })
                * context.horizontal_scale
        })
        .sum();
    let delta = new_advance - original_advance;
    let page = cached_page_or_reject!(cache, page_index);
    if layout_overflows(
        page,
        &selected,
        delta,
        original_advance,
        context,
        opts.max_width_delta_em,
    ) {
        return Ok(Attempt {
            status: ReplacementStatus::SkippedLayout,
            report: AttemptReport {
                original_text,
                original_advance: Some(original_advance),
                new_advance: Some(new_advance),
                scanned_pages: scan.scanned_pages,
                scan_incomplete: scan.incomplete,
                ..AttemptReport::default()
            },
            risks,
            gaps,
        });
    }
    let tj_delta = delta * 1000.0 / (context.font_size * context.horizontal_scale);
    let (Some(first), Some(last)) = (selected.glyphs.first(), selected.glyphs.last()) else {
        return Ok(rejected(
            ReplacementStatus::NothingFound,
            AttemptReport::default(),
        ));
    };
    let new_bytes = chosen
        .iter()
        .flat_map(|c| c.bytes.clone())
        .collect::<Vec<_>>();
    let span = SelectionSpan {
        op_index: first.op_index,
        first_operand_index: first.operand_index,
        first_start: first.byte_offset,
        last_operand_index: last.operand_index,
        last_end: last.byte_offset + usize::from(last.code_len),
    };
    let Some(rewritten) = rewrite_selected(
        &cached_page_or_reject!(cache, page_index).content.operations,
        span,
        &new_bytes,
        tj_delta,
    ) else {
        return Ok(Attempt {
            status: ReplacementStatus::SkippedUnsupportedText,
            report: AttemptReport {
                original_text,
                original_advance: Some(original_advance),
                new_advance: Some(new_advance),
                tj_delta: Some(tj_delta),
                scanned_pages: scan.scanned_pages,
                scan_incomplete: scan.incomplete,
                ..AttemptReport::default()
            },
            risks,
            gaps,
        });
    };
    let encoded = Content {
        operations: rewritten,
    };
    let Ok(encoded_bytes) = encoded.encode() else {
        return Ok(Attempt {
            status: ReplacementStatus::SkippedContent,
            report: AttemptReport {
                original_text,
                original_advance: Some(original_advance),
                new_advance: Some(new_advance),
                tj_delta: Some(tj_delta),
                scanned_pages: scan.scanned_pages,
                scan_incomplete: scan.incomplete,
                ..AttemptReport::default()
            },
            risks,
            gaps,
        });
    };
    let old_contents = doc.get_page_contents(page_id);
    let old_contents_object = doc
        .get_dictionary(page_id)
        .ok()
        .and_then(|page| page.get(b"Contents").ok())
        .cloned();
    let new_stream = doc.add_object({
        let mut stream = Stream::new(dictionary! {}, encoded_bytes.clone());
        let _ = stream.compress();
        stream
    });
    set_contents(doc, page_id, Object::Reference(new_stream));

    let verified = Content::decode(&encoded_bytes)
        .ok()
        .and_then(|after_content| interpret_content(doc, page_id, &after_content).ok())
        .is_some_and(|after| {
            cache.page(page_index).is_some_and(|before| {
                verify_suffix(
                    &before.text,
                    &after,
                    selected.start,
                    selected.end,
                    replacement.new_text.chars().count(),
                )
            })
        });
    if !verified {
        if let Some(previous) = old_contents_object {
            set_contents(doc, page_id, previous);
        }
        doc.objects.remove(&new_stream);
        return Ok(Attempt {
            status: ReplacementStatus::SkippedVerification,
            report: AttemptReport {
                replaced_glyphs: selected.glyphs.len(),
                original_text,
                original_advance: Some(original_advance),
                new_advance: Some(new_advance),
                tj_delta: Some(tj_delta),
                scanned_pages: scan.scanned_pages,
                scan_incomplete: scan.incomplete,
            },
            risks,
            gaps,
        });
    }
    for old in old_contents {
        if !is_referenced(doc, old) {
            doc.objects.remove(&old);
        }
    }
    Ok(Attempt {
        status: ReplacementStatus::Replaced,
        report: AttemptReport {
            replaced_glyphs: selected.glyphs.len(),
            original_text,
            original_advance: Some(original_advance),
            new_advance: Some(new_advance),
            tj_delta: Some(tj_delta),
            scanned_pages: scan.scanned_pages,
            scan_incomplete: scan.incomplete,
        },
        risks,
        gaps,
    })
}

pub(super) fn rejected(status: ReplacementStatus, report: AttemptReport) -> Attempt {
    Attempt {
        status,
        report,
        risks: Vec::new(),
        gaps: Vec::new(),
    }
}
