import { z } from 'zod'
import { m } from '@/paraglide/messages'

export const emailSchema = z
  .string()
  .min(1, { error: () => m['auth.email_required']() })
  .email({ error: () => m['auth.email_invalid']() })
export const passwordSchema = z.string().min(8, { error: () => m['auth.password_min_length']() })
export const usernameSchema = z.string().min(3, { error: () => m['auth.username_min_length']() })

export const loginSchema = z.object({
  // min(1) first: the empty case must say "required". A bare union reports
  // zod v4's hardcoded "Invalid input" default for every failure (non-i18n,
  // misleading for empty input), so the union only handles format errors.
  username: z
    .string()
    .min(1, { error: () => m['auth.username_or_email_required']() })
    .pipe(
      z.union([usernameSchema, emailSchema], {
        error: () => m['auth.username_or_email_invalid'](),
      })
    ),
  password: passwordSchema,
})

// Directory credentials are owned by the enterprise directory, not Herald:
// only non-empty bounds apply (no local 8..36 password policy, wider username
// space than local usernames).
export const ldapLoginSchema = z.object({
  username: z
    .string()
    .min(1, { error: () => m['auth.ldap.username_required']() })
    .max(254, { error: () => m['auth.ldap.username_max_length']() }),
  password: z
    .string()
    .min(1, { error: () => m['auth.ldap.password_required']() })
    .max(512, { error: () => m['auth.ldap.password_max_length']() }),
})

export const createUserSchema = z.object({
  email: emailSchema,
  password: passwordSchema,
  nickname: z.string().min(2).max(50).optional(),
  // Admin writes toggle enable/disable only (backend rejects the other
  // UserStatus variants on this endpoint).
  status: z.enum(['normal', 'forbidden']).optional(),
  roleIds: z.array(z.string()).min(1, { error: () => m['auth.role_required']() }),
})

export const updateUserSchema = z.object({
  email: emailSchema,
  nickname: z.string().min(2).max(50).optional(),
  status: z.enum(['normal', 'forbidden']).optional(),
})

export const changePasswordSchema = z
  .object({
    oldPass: z.string().min(1, { error: () => m['auth.current_password_required']() }),
    newPass: passwordSchema,
    confirmPass: z.string().min(8, { error: () => m['auth.password_min_length']() }),
  })
  .superRefine((data, ctx) => {
    if (data.newPass !== data.confirmPass) {
      ctx.addIssue({
        code: z.ZodIssueCode.custom,
        message: m['profile.passwords_dont_match'](),
        path: ['confirmPass'],
      })
    }
  })

export type LoginFormData = z.infer<typeof loginSchema>
export type LdapLoginFormData = z.infer<typeof ldapLoginSchema>
export type CreateUserData = z.infer<typeof createUserSchema>
export type CreateUserFormData = z.infer<typeof createUserSchema>
export type UpdateUserFormData = z.infer<typeof updateUserSchema>
export type ChangePasswordFormData = z.infer<typeof changePasswordSchema>

// Permission schemas — resource and action are entered as separate fields and
// joined into the `resource.action` name the API expects. Part format matches
// the backend name-parsing rule; combined length mirrors the backend limit
// (api-admin permission_definitions/types.rs: name max 36 including the dot).
const permissionPartSchema = z
  .string()
  .min(1, { error: () => m['permissions.part_required']() })
  .regex(/^[a-z0-9_]+$/, { error: () => m['permissions.part_format']() })

export const permissionDescriptionSchema = z
  .string()
  .max(255, { error: () => m['permissions.description_max_length']() })
  .optional()

export const createPermissionSchema = z
  .object({
    resource: permissionPartSchema,
    action: permissionPartSchema,
    description: permissionDescriptionSchema,
  })
  .superRefine((data, ctx) => {
    if (data.resource.length + data.action.length > 35) {
      ctx.addIssue({
        code: z.ZodIssueCode.custom,
        message: m['permissions.name_max_length'](),
        path: ['action'],
      })
    }
  })

// Create and update share the same resource/action/description contract:
// one definition, so the backend-mirroring combined-length rule cannot
// drift between the two dialogs.
export const updatePermissionSchema = createPermissionSchema

export type CreatePermissionFormData = z.infer<typeof createPermissionSchema>
export type UpdatePermissionFormData = z.infer<typeof updatePermissionSchema>

// Role schemas
export const roleNameSchema = z
  .string()
  .min(1, { error: () => m['roles.name_required']() })
  .max(100, { error: () => m['roles.name_max_length']() })
  .regex(/^[a-zA-Z0-9_-]+$/, { error: () => m['roles.name_format']() })
  .refine((val) => !val.includes(' '), { error: () => m['roles.name_no_spaces']() })
  .refine((val) => !val.includes('--'), { error: () => m['roles.name_no_consecutive_hyphens']() })

export const roleDescriptionSchema = z
  .string()
  .max(500, { error: () => m['roles.description_max_length']() })
  .optional()

export const createRoleSchema = z.object({
  name: roleNameSchema,
  description: roleDescriptionSchema,
})

export const updateRoleSchema = z.object({
  name: roleNameSchema,
  description: roleDescriptionSchema,
})

export type CreateRoleFormData = z.infer<typeof createRoleSchema>
export type UpdateRoleFormData = z.infer<typeof updateRoleSchema>
