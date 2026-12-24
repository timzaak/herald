
import { readFileSync, existsSync } from 'fs'
import { join } from 'path'

export function calculateSimilarity(str1: string, str2: string): number {
  const len1 = str1.length
  const len2 = str2.length

  if (len1 === 0) return len2 === 0 ? 1 : 0
  if (len2 === 0) return 0

  const matrix: number[][] = []
  for (let i = 0; i <= len1; i++) {
    matrix[i] = [i]
  }
  for (let j = 0; j <= len2; j++) {
    matrix[0][j] = j
  }

  for (let i = 1; i <= len1; i++) {
    for (let j = 1; j <= len2; j++) {
      const cost = str1[i - 1] === str2[j - 1] ? 0 : 1
      matrix[i][j] = Math.min(
        matrix[i - 1][j] + 1, // deletion
        matrix[i][j - 1] + 1, // insertion
        matrix[i - 1][j - 1] + cost // substitution
      )
    }
  }

  const distance = matrix[len1][len2]
  const maxLen = Math.max(len1, len2)

  return 1 - distance / maxLen
}

export function extractTestid(selector: string): string | null {
  const attrMatch = selector.match(/data-testid\s*=\s*["']([^"']+)["']/)
  if (attrMatch) {
    return attrMatch[1]
  }

  const bracketMatch = selector.match(/\[data-testid\s*=\s*["']([^"']+)["']\]/)
  if (bracketMatch) {
    return bracketMatch[1]
  }

  return null
}

export function findSimilarSelectors(
  targetTestid: string,
  frontendTestids: string[],
  threshold: number = 0.7
): Array<{ testid: string; similarity: number }> {
  const results = frontendTestids
    .map((testid) => ({
      testid,
      similarity: calculateSimilarity(targetTestid, testid),
    }))
    .filter((item) => item.similarity >= threshold)
    .sort((a, b) => b.similarity - a.similarity)

  return results
}

export function extractSelectorsFromTs(): string[] {
  const selectorsPath = join(__dirname, '../../selectors.ts')

  if (!existsSync(selectorsPath)) {
    return []
  }

  const content = readFileSync(selectorsPath, 'utf-8')

  const matches = content.matchAll(/data-testid\s*=\s*["']([^"']+)["']/g)
  return Array.from(matches).map((match) => match[1])
}

export function extractFrontendTestids(): string[] {
  const frontendPath = join(process.cwd(), '../frontend/src')

  if (!existsSync(frontendPath)) {
    return []
  }

  try {
    const { readdirSync, readFileSync } = require('fs')
    const { join: pathJoin } = require('path')

    const testids = new Set<string>()

    function scanDirectory(dir: string) {
      try {
        const entries = readdirSync(dir, { withFileTypes: true })

        for (const entry of entries) {
          const fullPath = pathJoin(dir, entry.name)

          if (entry.isDirectory()) {
            if (!entry.name.startsWith('.') && entry.name !== 'node_modules') {
              scanDirectory(fullPath)
            }
          } else if (entry.isFile() && (entry.name.endsWith('.tsx') || entry.name.endsWith('.ts'))) {
            const content = readFileSync(fullPath, 'utf-8')
            const matches = content.matchAll(/data-testid\s*=\s*["']([^"']+)["']/g)

            for (const match of matches) {
              testids.add(match[1])
            }
          }
        }
      } catch (error) {
      }
    }

    scanDirectory(frontendPath)

    return Array.from(testids)
  } catch (error) {
    console.error('[SelectorValidator] Failed to scan frontend testids:', error)
    return []
  }
}

export function checkFrontendCode(testid: string): boolean {

  const frontendTestids = extractFrontendTestids()
  return frontendTestids.includes(testid)
}

export type RecommendationType =
  | 'SPELLING_ERROR'
  | 'MISSING_TESTID'
  | 'FRONTEND_RENDER'
  | 'OK'

export interface ValidationResult {
  testSelector: string
  testid: string | null
  inSelectorsTs: boolean
  inFrontend: boolean
  similarSelectors: string[]
  similarity: number
  recommendation: RecommendationType
  suggestedFix?: string
}

export async function validateSelector(
  testSelector: string,
  options: {
    similarityThreshold?: number
    spellingThreshold?: number
  } = {}
): Promise<ValidationResult> {
  const { similarityThreshold = 0.7, spellingThreshold = 0.8 } = options

  const testid = extractTestid(testSelector)

  if (!testid) {
    return {
      testSelector,
      testid: null,
      inSelectorsTs: false,
      inFrontend: false,
      similarSelectors: [],
      similarity: 0,
      recommendation: 'OK', // Not a data-testid selector, assume OK
    }
  }

  const selectorsTestids = extractSelectorsFromTs()
  const inSelectorsTs = selectorsTestids.includes(testid)

  const inFrontend = checkFrontendCode(testid)

  const frontendTestids = extractFrontendTestids()
  const similarSelectors = findSimilarSelectors(
    testid,
    frontendTestids,
    similarityThreshold
  )

  const topSimilarity =
    similarSelectors.length > 0 ? similarSelectors[0].similarity : 0

  let recommendation: RecommendationType
  let suggestedFix: string | undefined

  if (topSimilarity >= spellingThreshold && !inFrontend) {
    recommendation = 'SPELLING_ERROR'
    suggestedFix = similarSelectors[0].testid
  } else if (!inFrontend && similarSelectors.length === 0) {
    recommendation = 'MISSING_TESTID'
  } else if (inFrontend && !inSelectorsTs) {
    recommendation = 'FRONTEND_RENDER'
  } else {
    recommendation = 'OK'
  }

  return {
    testSelector,
    testid,
    inSelectorsTs,
    inFrontend,
    similarSelectors: similarSelectors.map((s) => s.testid),
    similarity: topSimilarity,
    recommendation,
    suggestedFix,
  }
}

export async function validateSelectors(
  selectors: string[],
  options?: Parameters<typeof validateSelector>[1]
): Promise<ValidationResult[]> {
  const results = await Promise.all(
    selectors.map((selector) => validateSelector(selector, options))
  )
  return results
}

export function generateDiagnosticMessage(
  result: ValidationResult
): string {
  const { testSelector, testid, recommendation, similarSelectors, similarity, suggestedFix } = result

  switch (recommendation) {
    case 'SPELLING_ERROR':
      return `Selector spelling error detected:
- Test selector: ${testSelector}
- Extracted testid: "${testid}"
- Similar selector found: "${suggestedFix}" (similarity: ${(similarity * 100).toFixed(1)}%)
- Recommendation: Correct test selector to use "${suggestedFix}"
- Fix: demo-dev should update the test selector`

    case 'MISSING_TESTID':
      return `Frontend missing data-testid:
- Test selector: ${testSelector}
- Extracted testid: "${testid}"
- Frontend status: Not found in frontend code
- Recommendation: Add data-testid="${testid}" to the frontend component
- Fix: frontend-dev should add the missing data-testid attribute`

    case 'FRONTEND_RENDER':
      return `Selector exists but may have rendering issues:
- Test selector: ${testSelector}
- Extracted testid: "${testid}"
- Frontend status: Found in frontend code
- Recommendation: Check element visibility, rendering, or accessibility
- Fix: Continue with Step 2.7 (Deep Element Accessibility Check)`

    case 'OK':
      return `Selector validation passed:
- Test selector: ${testSelector}
- Extracted testid: "${testid}"
- Validation: Selector is correct and exists in frontend
- Recommendation: Continue with other diagnostic checks`

    default:
      return `Unknown validation result for selector: ${testSelector}`
  }
}
