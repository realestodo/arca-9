export {
  blockSnapshotFromComponentView,
  getBlockSlotChildren,
  getBlockSortedSlotNames,
  isArcaMarkdownShortcutEnabled,
  normalizeArcaHexId,
  readBlockBigIntField,
  readBlockBoolField,
  readBlockFieldValue,
  readBlockFloatField,
  readBlockIntField,
  readBlockMapField,
  readBlockOwnedTextId,
  readBlockPrimaryOwnedTextId,
  readBlockReferenceField,
  readBlockStringField,
  resolveBlockOwnedTextFieldName,
  textSnapshotFromTextView,
  type ArcaAssetUrlMeta,
  type ArcaBlockActions,
  type ArcaBlockChartPoint,
  type ArcaBlockChartProjection,
  type ArcaBlockNodeSnapshot,
  type ArcaBlockStyle,
  type ArcaBlockTableCell,
  type ArcaBlockTableCellValue,
  type ArcaBlockTableProjection,
  type ArcaBlockTableRow,
  type ArcaBlockTextAlignment,
  type ArcaDocumentTableLayout,
  type ArcaEditorShortcutOptions,
  type ArcaEmbedProviderId,
  type ArcaFootnoteEntry,
  type ArcaFootnoteIndex,
  type ArcaListKind,
  type ArcaListLevelConfig,
  type ArcaListOrdinalEntry,
  type ArcaMarkdownShortcutKind,
  type ArcaMediaBoxAlignment,
  type ArcaMediaUrlMode,
  type ArcaMediaUrlPolicy,
  type ArcaMediaUrlPolicyByDefinition,
  type ArcaTableCellLayout,
  type ArcaTableColumnSpec,
  type ArcaTableRowLayout,
  type ArcaTextNodeSnapshot,
  type ArcaTocEntry,
} from "./types";

export {
  buildDocumentTableLayout,
  compareUnicodeCodePoints,
  computeFlatListOrdinals,
  computeFootnoteIndex,
  computeTableOfContents,
  decodeStrictAsciiHexBytes,
  deriveDatasetChartProjection,
  deriveDatasetTableProjection,
  formatListMarker,
  getFootnoteComponentId,
  getFootnoteOrdinal,
  isTableCellCovered,
  orderedTraversalSlotNames,
  parseArcaBlockStyle,
  validateRemoteMediaUrl,
} from "./derivations";

export {
  ArcaBlockLocalState,
  ArcaEmbeddedBlockDataSource,
  ArcaInMemoryBlockDataSource,
  ArcaThinBlockDataSource,
  createArcaEmbeddedBlockDataSource,
  createArcaThinBlockDataSource,
  utf16OffsetToScalarIndex,
  type ArcaBlockDataSource,
  type ArcaEmbeddedBlockDataSourceOptions,
  type ArcaEmbeddedPatchEventLike,
  type ArcaEmbeddedSnapshotLike,
  type ArcaEmbeddedStoreLike,
  type ArcaInMemoryBlockDataSourceInit,
  type ArcaInMemoryFromDocumentOptions,
  type ArcaInMemoryImportOptions,
  type ArcaThinAttachOptions,
  type ArcaThinBlockDataSourceOptions,
  type ArcaThinCommandOptionsLike,
  type ArcaThinCommandOutcomeLike,
  type ArcaThinPatchEventLike,
  type ArcaThinSnapshotLike,
  type ArcaThinStoreLike,
  type ArcaUnsubscribe,
} from "./data_source";

export {
  ARCA_IN_MEMORY_DOCUMENT_VERSION,
  deserializeInMemoryDocument,
  exportInMemoryDocumentHtml,
  exportInMemoryDocumentPlainText,
  serializeInMemoryDocument,
  type ArcaInMemoryDocumentSnapshotV1,
  type ArcaInMemoryDocumentState,
  type ArcaSerializedAuthor,
  type ArcaSerializedBlockNode,
  type ArcaSerializedComment,
  type ArcaSerializedCommentMessage,
  type ArcaSerializedFieldView,
  type ArcaSerializedInlineAtom,
  type ArcaSerializedLifecycle,
  type ArcaSerializedMarkRange,
  type ArcaSerializedPlacementTarget,
  type ArcaSerializedTextNode,
} from "./in_memory_snapshot";

export {
  ARCA_COMMAND_REFUSED_CODE,
  ArcaBlockCommandRefusedError,
  isArcaBlockCommandRefusedError,
  reportArcaCommandError,
  type ArcaBlockCommandIntent,
  type ArcaBlockCommandKind,
  type ArcaBlockCommandMarkAction,
} from "./command_refusal";

export {
  createArcaGuardedBlockDataSource,
  type ArcaBlockCommandPolicy,
} from "./guarded_data_source";

export {
  ArcaUndoCheckpointInvalidError,
  classifyArcaUndoMarkError,
  type ArcaUndoCheckpoint,
  type ArcaUndoCheckpointInvalidReason,
} from "./undo_checkpoint";

export {
  OFFICIAL_MARK_KEYS,
  blockTypeIdForSpec,
  buildRichTextCopySteps,
  computeMoveByDeltaNeighbors,
  countUnicodeScalars,
  defaultArcaMarkBoundaryMode,
  extractPlainTextForCopy,
  inheritedSplitFields,
  initialFieldsForBlockSpec,
  isArcaMarkActiveAcrossRange,
  isTableRowHeader,
  normalizeArcaInlineKind,
  normalizeArcaMarkCborValue,
  normalizeArcaMarkKey,
  resolveArcaPlacement,
  resolveBlockSpecDefinition,
  scalarIndexToUtf16Offset,
  textPolicyForBlockType,
  withCellAttributeHeader,
  type ArcaApplyBlockShortcutOptions,
  type ArcaBlockCreateSpec,
  type ArcaBlockPlacement,
  type ArcaColumnResult,
  type ArcaConvertBlockResult,
  type ArcaCreatedBlockResult,
  type ArcaDeleteBlockResult,
  type ArcaMarkKey,
  type ArcaMergeBlockResult,
  type ArcaPendingMarkOp,
  type ArcaSplitBlockOptions,
  type ArcaSplitBlockResult,
  type ArcaTableColumnResult,
  type ArcaTableRowResult,
  type ArcaTextTriggerRange,
  type ArcaTextTriggerReplaceMode,
  type ResolvedArcaPlacement,
} from "./editor_commands";

export {
  applyUtf16SelectionToDom,
  detectInlineTrigger,
  detectMarkdownBlockShortcut,
  domPointToUtf16Offset,
  extractCanonicalTextFromDom,
  measureNodeUtf16Length,
  parseRichHtmlPaste,
  readDomSelectionUtf16,
  utf16OffsetToDomPoint,
  type ArcaDomPoint,
  type ArcaDomUtf16Selection,
  type ArcaEditorRect,
  type ArcaInlineTriggerMatch,
  type ArcaMarkdownShortcutMatch,
  type ArcaParsedPasteBlock,
} from "./rich_text_dom";

export {
  ArcaEditorController,
  type ArcaActiveMarksSnapshot,
  type ArcaBlockPasteLocation,
  type ArcaControllerUnsubscribe,
  type ArcaDocumentSelectionMarkCommands,
  type ArcaEditorSelectionState,
  type ArcaMentionTriggerEvent,
  type ArcaMountedEditorHandle,
  type ArcaSlashTriggerEvent,
} from "./editor_controller";

export {
  buildDocumentRange,
  buildSingleEditorRange,
  createDocumentSelectionState,
  documentRangeBlockIds,
  documentRangeTextSlices,
  isCommandRefusedError,
  isFlowPlacementTarget,
  listDocumentRangeIntents,
  markableTextSlices,
  nextGraphemeBoundary,
  nextWordBoundary,
  normalizeDocumentPoint,
  orderDocumentSelection,
  planDocumentRangeEdit,
  previousGraphemeBoundary,
  previousWordBoundary,
  resolveDocumentRangeEffects,
  sameDocumentSelectionState,
  selectionCollapseDirection,
  selectionMoveKind,
  utf16ToScalarIndex,
  type ArcaDocumentPoint,
  type ArcaDocumentRange,
  type ArcaDocumentRangeDecisions,
  type ArcaDocumentRangeEffects,
  type ArcaDocumentRangeIntentSpec,
  type ArcaDocumentRangeMarkRequest,
  type ArcaDocumentRangePlan,
  type ArcaDocumentRangeText,
  type ArcaDocumentSelection,
  type ArcaDocumentSelectionState,
  type ArcaDocumentTextSlice,
  type ArcaDocumentTreeReader,
  type ArcaMarkableSlice,
  type ArcaOrderedDocumentSelection,
  type ArcaOrderedEditorRef,
  type ArcaSelectionCollapseDirection,
  type ArcaSelectionKeyInput,
  type ArcaSelectionMoveKind,
} from "./document_selection";

export {
  ARCA_CLIPBOARD_MIME,
  ARCA_CLIPBOARD_VERSION,
  cborToClipboardJson,
  clipboardBlockFromSlice,
  clipboardBlockPlainText,
  clipboardBlockSpec,
  clipboardBlockToTextSnapshot,
  clipboardBlocksFromParsedPaste,
  clipboardBlocksFromPlainText,
  clipboardJsonToCbor,
  isClipboardCarriedBlockType,
  parseArcaClipboardPayload,
  resolveClipboardReplacement,
  serializeDocumentRange,
  type ArcaClipboardBlock,
  type ArcaClipboardCbor,
  type ArcaClipboardFieldValue,
  type ArcaClipboardInline,
  type ArcaClipboardMark,
  type ArcaClipboardPayload,
  type ArcaDocumentRangeReplacement,
  type ArcaSerializableSlice,
  type ArcaSerializedClipboard,
} from "./clipboard_serializer";

export {
  ARCA_DOCUMENT_RANGE_NOOP,
  buildDocumentRangeScript,
  type ArcaDocumentRangeCaret,
  type ArcaDocumentRangeCreation,
  type ArcaDocumentRangeResult,
  type ArcaDocumentRangeScript,
  type ArcaDocumentRangeStartEdit,
  type ArcaDocumentRangeTail,
  type ArcaDocumentRangeTextCopy,
} from "./document_range_script";

export {
  createArcaDocumentSelectionLayer,
  type ArcaDocumentSelectionLayer,
  type ArcaDocumentSelectionLayerOptions,
} from "./document_selection_layer";

export {
  ARCA_DOCUMENT_SELECTION_HIGHLIGHT,
  ArcaDocumentSelectionPainter,
  createArcaDocumentSelectionPresenter,
  ensureArcaDocumentSelectionStyles,
  type ArcaDocumentSelectionPaintInput,
  type ArcaDocumentSelectionPresenter,
  type ArcaDocumentSelectionPresenterOptions,
} from "./document_selection_paint";

export {
  ArcaDocumentSelectionCommands,
  createArcaDocumentSelectionEditing,
  type ArcaDocumentSelectionEditing,
  type ArcaDocumentSelectionEditingOptions,
} from "./document_selection_editing";

export {
  createArcaDocumentSelectionClipboard,
  type ArcaDocumentSelectionClipboard,
  type ArcaDocumentSelectionClipboardOptions,
} from "./document_selection_clipboard";

export {
  DEFAULT_ARCA_BLOCK_THEME,
  arcaStyled,
  arcaThemeStyleVariables,
  mergeArcaBlockTheme,
  resolveCalloutTone,
  resolveThemeChartColor,
  resolveThemeHeadingSize,
  sanitizeCssColor,
  type ArcaBlockTheme,
  type ArcaCalloutTone,
} from "./theme";

export {
  ArcaBlockTextEditor,
  ArcaRichTextEditor,
  ArcaRichTextView,
  computeBlockUtf16ReplacementDiff,
  remapUtf16SelectionForTextChange,
  splitArcaRichTextSegments,
  type ArcaBlockTextEditorProps,
  type ArcaNormalizedInlineKind,
  type ArcaResolvedTextMarks,
  type ArcaRichTextSegment,
  type ArcaRichTextViewProps,
  type ArcaUtf16ReplacementDiff,
} from "./rich_text";

export {
  ArcaListItemFrame,
  registerOfficialTextBlocks,
  type ArcaListItemFrameProps,
} from "./text_blocks";

export {
  normalizeColumnGroupWeights,
  parseColumnDecimalPercent,
  registerOfficialContainerBlocks,
} from "./container_blocks";

export {
  ArcaMediaCaptionView,
  DEFAULT_ARCA_EMBED_PROVIDERS,
  compareExcalidrawElements,
  computeExcalidrawElementBounds,
  computeExcalidrawViewport,
  parseExcalidrawElement,
  registerOfficialMediaBlocks,
  resolveArcaEmbedPlayer,
  resolveArcaMediaInfo,
  resolveArcaMediaUrlMode,
  sortExcalidrawElements,
  type ArcaExcalidrawElement,
  type ArcaExcalidrawRect,
  type ArcaExcalidrawViewport,
  type ArcaMediaCaptionViewProps,
  type ArcaResolvedEmbedPlayer,
  type ArcaResolvedMediaInfo,
} from "./media_blocks";

export {
  computeChartBarMetrics,
  registerOfficialTableAndDataBlocks,
  type ArcaChartBarMetric,
} from "./table_data_blocks";

export {
  ArcaBlockRendererRegistry,
  ArcaUnknownBlockFallback,
  OFFICIAL_BLOCK_TYPE_IDS,
  createArcaBlockRenderContext,
  createStandardArcaBlockRegistry,
  type ArcaBlockRenderContext,
  type ArcaBlockRenderSlotOptions,
  type ArcaBlockRenderer,
  type ArcaBlockRendererKey,
  type ArcaBlockRendererRegistryOptions,
  type ArcaUnknownBlockFallbackProps,
  type CreateArcaBlockRenderContextInput,
} from "./registry";

export {
  ArcaBlockNode,
  ArcaDocumentView,
  type ArcaBlockNodeProps,
  type ArcaDocumentViewProps,
} from "./document_view";

export {
  ArcaParticipantList,
  useArcaPresence,
  type ArcaParticipantListProps,
  type ArcaPresenceOptions,
  type ArcaViewPresence,
} from "./presence";

export {
  createArcaListId,
  isArcaTextMergeTarget,
  resolveNumberedListIdForNewItem,
  type ArcaNumberedListIdInput,
} from "./editor_commands";

export {
  collectBlockSubtreeIds,
  findEnclosingTableCell,
  resolveTableCellStep,
  type ArcaEnclosingTableCell,
  type ArcaTableCellStep,
} from "./table_navigation";

export {
  ARCA_EXIT_CONTAINER_TYPE_IDS,
  resolveContainerExitContext,
  type ArcaContainerExitContext,
} from "./editor_commands";

export {
  ARCA_CODE_INDENT_UNIT,
  computeCodeIndentEdit,
  type ArcaCodeIndentEdit,
} from "./code_indent";

export {
  isNodeInsideTriggerSurface,
  type ArcaInlineTriggerOptions,
} from "./rich_text_dom";

export type {
  ArcaMentionTriggerOptions,
  ArcaTriggerKey,
  ArcaTriggerKeyDownInput,
} from "./editor_controller";

export {
  computeBlockDropPosition,
  hasFilesInDragTypes,
  htmlContainsImage,
  isBlockInSubtree,
  pickNearestBlockByY,
  planArcaBlockMove,
  planBlockMoveNeighbors,
  type ArcaBlockDropCandidate,
  type ArcaBlockDropReader,
  type ArcaBlockMovePlan,
} from "./block_drag";

export { DEFAULT_ARCA_LINK_SCHEMES, validateArcaLinkUrl } from "./derivations";

export {
  ARCA_COLUMN_GROUP_MAX_COLUMNS,
  clampArcaColumnGroupCount,
  planColumnCollapseAfterRemoval,
  type ArcaColumnCollapsePlan,
} from "./editor_commands";

export {
  readPasteStyleIntent,
  type ArcaPasteHtmlOptions,
  type ArcaPasteStyleIntent,
} from "./rich_text_dom";

export type {
  ArcaBlockDragSession,
  ArcaBlockDropIndicator,
  ArcaBlockDropPlacement,
  ArcaBlockDropPosition,
  ArcaControllerViewBindings,
  ArcaDropRefusalReason,
} from "./editor_controller";

export type { ArcaInlineAtomRenderInfo } from "./types";

export type { ArcaRichTextSegmentOptions } from "./rich_text";
