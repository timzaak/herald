import { useCallback, useState } from 'react'
import { toast } from 'sonner'
import { getErrorMessage } from '@/lib/error-utils'
import { m } from '@/paraglide/messages'

/**
 * Invoice PDF download (UX-15): fetches the PDF as a blob through the SDK
 * (a bare <a download> would bypass auth); success starts the download.
 */
export function useInvoicePdfDownload() {
  const [downloadingInvoiceIds, setDownloadingInvoiceIds] = useState<ReadonlySet<string>>(new Set())

  const downloadPdf = useCallback(
    async (
      invoiceId: string,
      filename: string,
      fetchPdf: (invoiceId: string) => Promise<unknown>
    ) => {
      setDownloadingInvoiceIds((previous) => new Set(previous).add(invoiceId))
      try {
        const blob = await fetchPdf(invoiceId)
        if (!(blob instanceof Blob)) throw new Error('Unexpected invoice PDF response')
        const url = URL.createObjectURL(blob)
        const link = document.createElement('a')
        link.href = url
        link.download = filename
        document.body.appendChild(link)
        try {
          link.click()
        } finally {
          document.body.removeChild(link)
          URL.revokeObjectURL(url)
        }
      } catch (error) {
        toast.error(getErrorMessage(error) ?? m['billing.invoice_download_pdf_failed']())
      } finally {
        setDownloadingInvoiceIds((previous) => {
          const next = new Set(previous)
          next.delete(invoiceId)
          return next
        })
      }
    },
    []
  )

  return { downloadingInvoiceIds, downloadPdf }
}
