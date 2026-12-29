import { useEffect, useRef, useState } from 'react'
import { listUsers2 } from '@/lib/api-generated'
import type { UserResponse } from '@/lib/api-generated'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { X } from 'lucide-react'
import { m } from '@/paraglide/messages'

interface ActorUserFilterProps {
  /** Selected actor user id (URL-synced audit filter). */
  value?: string
  onChange: (actorId: string | undefined) => void
}

export function ActorUserFilter({ value, onChange }: ActorUserFilterProps) {
  const [query, setQuery] = useState('')
  const [results, setResults] = useState<UserResponse[] | null>(null)
  const [searching, setSearching] = useState(false)
  const [searchFailed, setSearchFailed] = useState(false)
  const [selectedEmail, setSelectedEmail] = useState<string | null>(null)
  const debounceRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const searchSeqRef = useRef(0)

  useEffect(() => {
    return () => {
      if (debounceRef.current) clearTimeout(debounceRef.current)
    }
  }, [])

  // External filter resets (e.g. "Clear filters") must clear the picker too,
  // or the input keeps showing a filter the table no longer applies.
  useEffect(() => {
    if (!value) {
      setQuery('')
      setSelectedEmail(null)
    }
  }, [value])

  const runSearch = async (email: string) => {
    const seq = ++searchSeqRef.current
    setSearching(true)
    setSearchFailed(false)
    try {
      const response = await listUsers2({
        query: { page: 0, pageSize: 8, email: email || undefined },
      })
      // Only the latest search may write state: a slow earlier request must
      // not overwrite newer results (or resurrect them after a clear).
      if (seq !== searchSeqRef.current) return
      if (response.error) throw response.error
      setResults(response.data?.items ?? [])
    } catch {
      if (seq !== searchSeqRef.current) return
      // Fall back to the manual id path instead of a dead end.
      setSearchFailed(true)
      setResults(null)
    } finally {
      if (seq === searchSeqRef.current) setSearching(false)
    }
  }

  const handleInputChange = (text: string) => {
    setQuery(text)
    setSelectedEmail(null)
    if (debounceRef.current) clearTimeout(debounceRef.current)
    const trimmed = text.trim()
    debounceRef.current = setTimeout(() => {
      if (trimmed.length < 2) {
        // Match the pre-picker bar: emptied input clears the applied filter.
        setResults(null)
        setSearchFailed(false)
        onChange(trimmed || undefined)
        return
      }
      if (trimmed.includes('@')) {
        void runSearch(trimmed)
      } else {
        // Raw id path: no "@" cannot be an email — apply it as the actor id
        // directly (also covers the search-unavailable fallback).
        setResults(null)
        setSearchFailed(false)
        onChange(trimmed)
      }
    }, 300)
  }

  const selectUser = (user: UserResponse) => {
    if (debounceRef.current) clearTimeout(debounceRef.current)
    setSelectedEmail(user.email)
    setQuery(user.email)
    setResults(null)
    setSearchFailed(false)
    onChange(user.id)
  }

  const clearSelection = () => {
    if (debounceRef.current) clearTimeout(debounceRef.current)
    setSelectedEmail(null)
    setQuery('')
    setResults(null)
    setSearchFailed(false)
    onChange(undefined)
  }

  return (
    <div className="space-y-1">
      <Label htmlFor="audit-actor-input">{m['audit.filter_actor_label']()}</Label>
      {value && !selectedEmail ? (
        <div className="flex items-center gap-2" data-testid="audit-actor-selected">
          <span className="rounded-md bg-muted px-2 py-1 font-mono text-xs">{value}</span>
          <Button
            variant="ghost"
            size="sm"
            onClick={clearSelection}
            aria-label={m['common.cancel']()}
            data-testid="audit-actor-clear-button"
          >
            <X className="h-4 w-4" />
          </Button>
        </div>
      ) : null}
      <div className="relative w-[240px]">
        <Input
          id="audit-actor-input"
          type="text"
          value={query}
          onChange={(e) => handleInputChange(e.target.value)}
          placeholder={m['audit.filter_actor_placeholder']()}
          className="w-[240px]"
          autoComplete="off"
          data-testid="audit-actor-input"
        />
        {results && results.length > 0 && (
          <div
            className="absolute z-10 mt-1 w-full rounded-md border bg-background shadow-md"
            data-testid="audit-actor-results"
          >
            {results.map((user) => (
              <button
                key={user.id}
                type="button"
                className="block w-full px-3 py-2 text-left text-sm hover:bg-accent"
                onClick={() => selectUser(user)}
                data-testid={`audit-actor-option-${user.email}`}
              >
                <span className="block truncate">{user.email}</span>
                <span className="block truncate font-mono text-xs text-muted-foreground">
                  {user.id}
                </span>
              </button>
            ))}
          </div>
        )}
        {searching && <p className="mt-1 text-xs text-muted-foreground">{m['common.loading']()}</p>}
        {results && results.length === 0 && !searching && !searchFailed && (
          <p className="mt-1 text-xs text-muted-foreground">{m['audit.filter_actor_no_match']()}</p>
        )}
        {searchFailed && (
          <p className="mt-1 text-xs text-muted-foreground">
            {m['audit.filter_actor_search_fallback']()}
          </p>
        )}
      </div>
    </div>
  )
}
