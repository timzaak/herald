
export { DiagnosticWorkflow } from './diagnostic-workflow'
export type {
  TestInfo,
  TestLogs,
  DiagnosticConfig,
  DiagnosticReport,
} from './diagnostic-workflow'

export { classifyFailure, formatClassificationResult } from './classifier'
export type {
  ClassificationResult,
} from './classifier'

export { enhanceError, addNetworkContext, formatErrorContext } from './error-enhancer'
export type {
  EnhancedErrorContext,
  ElementSnapshot,
} from './error-enhancer'

export { LogQuery } from './log-query'
export type {
  AggregatedLogs,
  QueryOptions,
  LogQueryResult,
} from './log-query'
export type { BackendLogEntry } from './log-query'

export {
  detectProblem,
  detectProblems,
  getProblemStatistics,
  formatDetectedProblem,
  hasKnownProblem,
  getHighestPriorityProblem,
} from './problem-detector'
export type {
  DetectedProblem,
  PatternMatch,
} from './problem-detector'

export {
  validateSelector,
  validateSelectors,
  generateDiagnosticMessage,
  calculateSimilarity,
  extractTestid,
  findSimilarSelectors,
  extractSelectorsFromTs,
  extractFrontendTestids,
  checkFrontendCode,
} from './selector-validator'
export type {
  ValidationResult,
  RecommendationType,
} from './selector-validator'

export { validateBackendHealth, formatValidationErrors, quickHealthCheck } from './api-validator'
export type {
  BackendHealthResponse,
  ValidationResult as ApiValidationResult,
  ValidationError as ApiValidationError,
  ValidationWarning as ApiValidationWarning,
  ValidationOptions as ApiValidationOptions,
} from './api-validator'
