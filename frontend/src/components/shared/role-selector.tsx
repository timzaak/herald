import { useMemo, useState } from 'react'
import { Check, ChevronsUpDown } from 'lucide-react'
import { cn } from '@/lib/utils'
import { Button } from '@/components/ui/button'
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from '@/components/ui/command'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Badge } from '@/components/ui/badge'
import { ADMIN_WEB_CONSOLE_CLIENT_ID } from '@/lib/constants/auth-constants'
import { m } from '@/paraglide/messages'

interface Role {
  id: string
  name: string
  /** Owning client; roles without one render in an unheaded group. */
  clientId?: string
}

interface RoleSelectorProps {
  roles: Role[]
  selectedRoleIds: string[]
  onChange: (roleIds: string[]) => void
  disabled?: boolean
  placeholder?: string
  /** clientId → display name; unknown clients fall back to the raw id. */
  clientNames?: Record<string, string>
}

interface RoleGroup {
  key: string
  heading?: string
  roles: Role[]
}

// Console roles come first, then third-party client groups in first-appearance
// order (the list query orders by created_at DESC); unattributed roles last.
function groupRoles(roles: Role[], clientNames?: Record<string, string>): RoleGroup[] {
  const consoleRoles: Role[] = []
  const byClient = new Map<string, Role[]>()
  const unattributed: Role[] = []
  for (const role of roles) {
    if (!role.clientId) {
      unattributed.push(role)
    } else if (role.clientId === ADMIN_WEB_CONSOLE_CLIENT_ID) {
      consoleRoles.push(role)
    } else {
      const list = byClient.get(role.clientId) ?? []
      list.push(role)
      byClient.set(role.clientId, list)
    }
  }
  const groups: RoleGroup[] = []
  if (consoleRoles.length > 0) {
    groups.push({ key: 'console', heading: m['shared.role_group_console'](), roles: consoleRoles })
  }
  for (const [clientId, clientRoles] of byClient) {
    groups.push({
      key: clientId,
      heading: clientNames?.[clientId] ?? clientId,
      roles: clientRoles,
    })
  }
  if (unattributed.length > 0) {
    groups.push({ key: 'ungrouped', roles: unattributed })
  }
  return groups
}

export function RoleSelector({
  roles,
  selectedRoleIds,
  onChange,
  disabled = false,
  placeholder = m['shared.select_roles'](),
  clientNames,
}: RoleSelectorProps) {
  const [open, setOpen] = useState(false)

  const groups = useMemo(() => groupRoles(roles, clientNames), [roles, clientNames])

  const selectedRoles = roles.filter((role) => selectedRoleIds.includes(role.id))

  const handleToggleRole = (roleId: string) => {
    if (selectedRoleIds.includes(roleId)) {
      onChange(selectedRoleIds.filter((id) => id !== roleId))
    } else {
      onChange([...selectedRoleIds, roleId])
    }
  }

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button
          variant="outline"
          role="combobox"
          aria-expanded={open}
          disabled={disabled}
          className="w-full justify-between"
          data-testid="role-selector-trigger"
        >
          {selectedRoles.length > 0 ? (
            <div className="flex flex-wrap gap-1">
              {selectedRoles.map((role) => (
                <Badge key={role.id} variant="secondary" title={role.clientId}>
                  {role.name}
                </Badge>
              ))}
            </div>
          ) : (
            <span className="text-muted-foreground">{placeholder}</span>
          )}
          <ChevronsUpDown className="ml-2 h-4 w-4 shrink-0 opacity-50" />
        </Button>
      </PopoverTrigger>
      <PopoverContent className="w-full p-0" align="start">
        <Command>
          <CommandInput
            placeholder={m['shared.search_roles']()}
            data-testid="role-selector-search"
          />
          <CommandList>
            <CommandEmpty>{m['shared.no_roles_found']()}</CommandEmpty>
            {groups.map((group) => (
              <CommandGroup key={group.key} heading={group.heading}>
                {group.roles.map((role) => (
                  <CommandItem
                    key={role.id}
                    value={`${role.name} ${role.clientId ?? ''} ${role.id}`}
                    onSelect={() => handleToggleRole(role.id)}
                    data-testid={`role-selector-item-${role.id}`}
                  >
                    <Check
                      className={cn(
                        'mr-2 h-4 w-4',
                        selectedRoleIds.includes(role.id) ? 'opacity-100' : 'opacity-0'
                      )}
                    />
                    <span className="truncate">{role.name}</span>
                    {role.clientId && role.clientId !== ADMIN_WEB_CONSOLE_CLIENT_ID && (
                      <span className="ml-auto text-xs text-muted-foreground">{role.clientId}</span>
                    )}
                  </CommandItem>
                ))}
              </CommandGroup>
            ))}
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  )
}
