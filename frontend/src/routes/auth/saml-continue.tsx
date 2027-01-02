import { createFileRoute } from '@tanstack/react-router'
import { SamlContinuePage } from '@/routes/$realmId/auth/saml-continue'
import { samlContinueSearchSchema } from '@/lib/schemas/search-params'
export const Route = createFileRoute('/auth/saml-continue')({
  validateSearch: (s) => samlContinueSearchSchema.parse(s),
  component: SamlContinuePage,
})
