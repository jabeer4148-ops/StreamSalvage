export type AppStep = 'broken' | 'reference' | 'repairing' | 'preview' | 'export';

export interface RepairState {
  step: AppStep;
  brokenFilePath: string | null;
  referenceFilePath: string | null;
  hasReferenceFile: boolean;
  skippedReference: boolean;
  repairProgress: number;
  repairLog: string[];
  repairedFilePath: string | null;
  previewFilePath: string | null;
  repairSuccess: boolean;
  /** Something to know about the repaired file before buying, e.g. that most of it was empty. */
  repairNotice: string | null;
  repairError: string | null;
  licenseKey: string | null;
  licenseValid: boolean;
  showExport: boolean;
}

export interface TauriRepairResult {
  success: boolean;
  output_path: string | null;
  preview_path: string | null;
  notice?: string | null;
  log: string[];
  error: string | null;
}
